//! Random-access encrypted file I/O with chunk caching and shared handles.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions as FsOpenOptions};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rand::rngs::OsRng;
use rand::RngCore;
use zeroize::Zeroizing;

use super::{PlainRelPath, RepoInner, VaultRepo};
use crate::constants::{
    CHUNK_OVERHEAD, DEFAULT_CHUNK_EXP, DEFAULT_CHUNK_SIZE, FILE_HEADER_LEN, FORMAT_VERSION,
    LEGACY_FORMAT_VERSION, MAX_PLAINTEXT_SIZE,
};
use crate::error::{Error, Result};
use crate::format::chunk::{decrypt_chunk_version, encrypt_chunk_version, fresh_nonce_seq};
use crate::format::header::{
    chunk_ciphertext_offset, ciphertext_size_from_plaintext_len, encode_header, parse_header,
    plaintext_size_from_ciphertext_len, FileHeader,
};

/// Maximum number of decrypted chunks kept per open file.
const CHUNK_CACHE_CAPACITY: usize = 64;

/// Options controlling [`VaultRepo::open_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    pub create_new: bool,
}

impl OpenOptions {
    /// Open an existing file for reading only.
    pub fn read_only() -> Self {
        Self {
            read: true,
            ..Self::default()
        }
    }

    /// Open an existing file for writing only.
    pub fn write_only() -> Self {
        Self {
            write: true,
            ..Self::default()
        }
    }

    /// Open an existing file for reading and writing.
    pub fn read_write() -> Self {
        Self {
            read: true,
            write: true,
            ..Self::default()
        }
    }

    fn validate(&self) -> Result<()> {
        if !self.read && !self.write {
            return Err(Error::InvalidArgument(
                "at least one of read or write must be enabled",
            ));
        }
        if (self.append || self.truncate || self.create || self.create_new) && !self.write {
            return Err(Error::InvalidArgument(
                "write access is required for create/truncate/append",
            ));
        }
        Ok(())
    }
}

struct CachedChunk {
    seq: Option<u32>,
    data: Zeroizing<Vec<u8>>,
}

struct ChunkCache {
    map: HashMap<u32, CachedChunk>,
    order: VecDeque<u32>,
    capacity: usize,
}

impl ChunkCache {
    fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn get(&mut self, index: u32) -> Option<(Option<u32>, Vec<u8>)> {
        if !self.map.contains_key(&index) {
            return None;
        }
        if let Some(pos) = self.order.iter().position(|&i| i == index) {
            self.order.remove(pos);
        }
        self.order.push_back(index);
        let chunk = self.map.get(&index)?;
        Some((chunk.seq, chunk.data.to_vec()))
    }

    fn insert(&mut self, index: u32, seq: Option<u32>, data: Vec<u8>) {
        if self.map.contains_key(&index) {
            if let Some(pos) = self.order.iter().position(|&i| i == index) {
                self.order.remove(pos);
            }
        } else {
            while self.map.len() >= self.capacity {
                let Some(evict) = self.order.pop_front() else {
                    break;
                };
                self.map.remove(&evict);
            }
        }
        self.order.push_back(index);
        self.map.insert(
            index,
            CachedChunk {
                seq,
                data: Zeroizing::new(data),
            },
        );
    }

    fn invalidate_from(&mut self, first: u32) {
        let keys: Vec<u32> = self
            .map
            .keys()
            .copied()
            .filter(|&index| index >= first)
            .collect();
        for key in keys {
            self.map.remove(&key);
        }
        self.order.retain(|&index| index < first);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

pub(crate) struct FileState {
    file: File,
    content_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
    header: FileHeader,
    size: u64,
    cache: ChunkCache,
}

impl FileState {
    fn num_chunks(size: u64) -> u64 {
        if size == 0 {
            0
        } else {
            size.div_ceil(DEFAULT_CHUNK_SIZE as u64)
        }
    }

    fn chunk_plain_len(size: u64, index: u64) -> Option<usize> {
        let count = Self::num_chunks(size);
        if index >= count {
            return None;
        }
        if index + 1 == count {
            let remainder = (size % DEFAULT_CHUNK_SIZE as u64) as usize;
            Some(if remainder == 0 {
                DEFAULT_CHUNK_SIZE
            } else {
                remainder
            })
        } else {
            Some(DEFAULT_CHUNK_SIZE)
        }
    }

    fn new_created(
        file: File,
        content_key: &[u8; 32],
        mac_key: &[u8; 32],
        header: FileHeader,
    ) -> Self {
        Self {
            file,
            content_key: Zeroizing::new(*content_key),
            mac_key: Zeroizing::new(*mac_key),
            header,
            size: 0,
            cache: ChunkCache::new(CHUNK_CACHE_CAPACITY),
        }
    }

    fn from_existing(file: File, content_key: &[u8; 32], mac_key: &[u8; 32]) -> Result<Self> {
        let len = file.metadata().map_err(Error::Io)?.len();
        if len < FILE_HEADER_LEN as u64 {
            return Err(Error::CorruptFile("truncated file header"));
        }
        let mut header_bytes = [0u8; FILE_HEADER_LEN];
        read_exact_at(&file, 0, &mut header_bytes).map_err(map_header_io)?;
        let header = parse_header(mac_key, &header_bytes)?;
        let size = plaintext_size_from_ciphertext_len(len)?;
        Ok(Self {
            file,
            content_key: Zeroizing::new(*content_key),
            mac_key: Zeroizing::new(*mac_key),
            header,
            size,
            cache: ChunkCache::new(CHUNK_CACHE_CAPACITY),
        })
    }

    /// Upgrade a legacy v1 file to current format v2 before any mutation.
    ///
    /// v1 and v2 keep identical header/chunk sizes, so each chunk can be
    /// decrypted and re-encrypted in place under a fresh file_id and v2
    /// nonce (file_id prefix || chunk_index || fresh seq). The v2 header is
    /// written only after all chunks are converted.
    fn ensure_current_format(&mut self) -> Result<()> {
        if self.header.format_version() == FORMAT_VERSION {
            return Ok(());
        }
        if self.header.format_version() != LEGACY_FORMAT_VERSION {
            return Err(Error::CorruptFile("unsupported file format version"));
        }
        let mut new_file_id = [0u8; 16];
        OsRng.fill_bytes(&mut new_file_id);
        let new_header_bytes = encode_header(&self.mac_key, &new_file_id, self.header.chunk_exp())?;
        let new_header = parse_header(&self.mac_key, &new_header_bytes)?;
        let chunk_count = Self::num_chunks(self.size) as u32;
        for index in 0..chunk_count {
            let (old_seq, plaintext) = self.load_chunk(index)?;
            let seq = fresh_nonce_seq(old_seq);
            let ciphertext = encrypt_chunk_version(
                FORMAT_VERSION,
                &self.content_key,
                &new_file_id,
                new_header.prefix(),
                index,
                seq,
                &plaintext,
            )?;
            write_all_at(&self.file, chunk_ciphertext_offset(index), &ciphertext)
                .map_err(map_io)?;
        }
        write_all_at(&self.file, 0, &new_header_bytes).map_err(map_io)?;
        self.file.sync_data().map_err(Error::Io)?;
        self.header = new_header;
        self.cache.clear();
        Ok(())
    }

    fn load_chunk(&mut self, index: u32) -> Result<(Option<u32>, Vec<u8>)> {
        if let Some(hit) = self.cache.get(index) {
            return Ok(hit);
        }
        let expected = Self::chunk_plain_len(self.size, index as u64)
            .ok_or(Error::CorruptFile("chunk index out of range"))?;
        let stored_len = expected + CHUNK_OVERHEAD;
        let offset = chunk_ciphertext_offset(index);
        let mut raw = vec![0u8; stored_len];
        read_exact_at(&self.file, offset, &mut raw).map_err(map_chunk_io)?;
        let seq_bytes: [u8; 4] = raw[..4]
            .try_into()
            .map_err(|_| Error::CorruptFile("missing chunk nonce sequence"))?;
        let seq = u32::from_be_bytes(seq_bytes);
        let plaintext = decrypt_chunk_version(
            self.header.format_version(),
            &self.content_key,
            self.header.file_id(),
            self.header.prefix(),
            index,
            &raw,
        )?;
        if plaintext.len() != expected {
            return Err(Error::CorruptFile(
                "chunk plaintext length does not match file size",
            ));
        }
        self.cache.insert(index, Some(seq), plaintext.clone());
        Ok((Some(seq), plaintext))
    }

    fn write_chunk(
        &mut self,
        index: u32,
        plaintext: Vec<u8>,
        previous_seq: Option<u32>,
    ) -> Result<()> {
        let seq = fresh_nonce_seq(previous_seq);
        let ciphertext = encrypt_chunk_version(
            FORMAT_VERSION,
            &self.content_key,
            self.header.file_id(),
            self.header.prefix(),
            index,
            seq,
            &plaintext,
        )?;
        write_all_at(&self.file, chunk_ciphertext_offset(index), &ciphertext).map_err(map_io)?;
        self.cache.insert(index, Some(seq), plaintext);
        Ok(())
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() || offset >= self.size {
            return Ok(0);
        }
        let available = (self.size - offset).min(buf.len() as u64) as usize;
        let mut out = vec![0u8; available];
        let mut done = 0usize;
        let mut pos = offset;
        while done < available {
            let chunk_index = (pos / DEFAULT_CHUNK_SIZE as u64) as u32;
            let inner = (pos % DEFAULT_CHUNK_SIZE as u64) as usize;
            let (_, chunk) = self.load_chunk(chunk_index)?;
            if inner >= chunk.len() {
                return Err(Error::CorruptFile("chunk boundary inconsistency"));
            }
            let take = (chunk.len() - inner).min(available - done);
            out[done..done + take].copy_from_slice(&chunk[inner..inner + take]);
            done += take;
            pos += take as u64;
        }
        buf[..available].copy_from_slice(&out);
        Ok(available)
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        self.ensure_current_format()?;
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(Error::FileTooLarge)?;
        if end > MAX_PLAINTEXT_SIZE {
            return Err(Error::FileTooLarge);
        }
        let old_size = self.size;
        let old_num_chunks = Self::num_chunks(old_size);
        let new_size = old_size.max(end);
        let start_chunk = (offset / DEFAULT_CHUNK_SIZE as u64) as u32;
        let end_chunk = ((end - 1) / DEFAULT_CHUNK_SIZE as u64) as u32;
        let first_chunk = if offset > old_size {
            if old_num_chunks == 0 {
                0
            } else if !old_size.is_multiple_of(DEFAULT_CHUNK_SIZE as u64) {
                (old_num_chunks - 1) as u32
            } else {
                old_num_chunks as u32
            }
        } else {
            start_chunk
        };

        for index_u64 in first_chunk as u64..=end_chunk as u64 {
            let index = index_u64 as u32;
            let expected = Self::chunk_plain_len(new_size, index_u64)
                .ok_or(Error::CorruptFile("internal chunk range error"))?;
            let (old_seq, mut plain) = if index_u64 < old_num_chunks {
                let (seq, existing) = self.load_chunk(index)?;
                if existing.len() > expected {
                    return Err(Error::CorruptFile("existing chunk larger than expected"));
                }
                let mut plain = existing;
                plain.resize(expected, 0);
                (seq, plain)
            } else {
                (None, vec![0u8; expected])
            };

            let chunk_start = index_u64 * DEFAULT_CHUNK_SIZE as u64;
            let chunk_end = chunk_start + expected as u64;
            let overlap_start = offset.max(chunk_start);
            let overlap_end = end.min(chunk_end);
            if overlap_start < overlap_end {
                let dst = (overlap_start - chunk_start) as usize;
                let src = (overlap_start - offset) as usize;
                let count = (overlap_end - overlap_start) as usize;
                plain[dst..dst + count].copy_from_slice(&data[src..src + count]);
            }
            self.write_chunk(index, plain, old_seq)?;
        }
        self.size = new_size;
        Ok(data.len())
    }

    fn set_len(&mut self, new_size: u64) -> Result<()> {
        if new_size > MAX_PLAINTEXT_SIZE {
            return Err(Error::FileTooLarge);
        }
        if new_size == self.size {
            return Ok(());
        }
        if self.header.format_version() != FORMAT_VERSION && new_size == 0 {
            // Truncating to zero needs only a fresh v2 header; no old chunks
            // need to be re-encrypted.
            if self.header.format_version() != LEGACY_FORMAT_VERSION {
                return Err(Error::CorruptFile("unsupported file format version"));
            }
            let mut new_file_id = [0u8; 16];
            OsRng.fill_bytes(&mut new_file_id);
            let header_bytes = encode_header(&self.mac_key, &new_file_id, self.header.chunk_exp())?;
            let header = parse_header(&self.mac_key, &header_bytes)?;
            self.file
                .set_len(FILE_HEADER_LEN as u64)
                .map_err(Error::Io)?;
            write_all_at(&self.file, 0, &header_bytes).map_err(map_io)?;
            self.file.sync_data().map_err(Error::Io)?;
            self.header = header;
            self.cache.clear();
            self.size = 0;
            return Ok(());
        }
        self.ensure_current_format()?;
        if new_size == 0 {
            self.cache.clear();
            self.file
                .set_len(FILE_HEADER_LEN as u64)
                .map_err(Error::Io)?;
            self.size = 0;
            return Ok(());
        }
        if new_size < self.size {
            let new_num_chunks = Self::num_chunks(new_size);
            let last_index = new_num_chunks - 1;
            let last = last_index as u32;
            let (old_seq, mut plain) = self.load_chunk(last)?;
            let keep_len = Self::chunk_plain_len(new_size, last_index)
                .ok_or(Error::CorruptFile("internal chunk range error"))?;
            if plain.len() < keep_len {
                return Err(Error::CorruptFile("chunk shorter than file size"));
            }
            plain.truncate(keep_len);
            self.write_chunk(last, plain, old_seq)?;
            let ct_len = ciphertext_size_from_plaintext_len(new_size)?;
            self.file.set_len(ct_len).map_err(Error::Io)?;
            self.size = new_size;
            self.cache.invalidate_from(new_num_chunks as u32);
            return Ok(());
        }

        // Extend with zero fill.
        let old_size = self.size;
        let old_num_chunks = Self::num_chunks(old_size);
        let new_num_chunks = Self::num_chunks(new_size);
        let first_chunk = if old_num_chunks == 0 {
            0
        } else if !old_size.is_multiple_of(DEFAULT_CHUNK_SIZE as u64) {
            (old_num_chunks - 1) as u32
        } else {
            old_num_chunks as u32
        };
        let last_chunk = (new_num_chunks - 1) as u32;
        for index_u64 in first_chunk as u64..=last_chunk as u64 {
            let index = index_u64 as u32;
            let expected = Self::chunk_plain_len(new_size, index_u64)
                .ok_or(Error::CorruptFile("internal chunk range error"))?;
            if index_u64 < old_num_chunks {
                let (old_seq, existing) = self.load_chunk(index)?;
                if existing.len() > expected {
                    return Err(Error::CorruptFile("existing chunk larger than expected"));
                }
                let mut plain = existing;
                plain.resize(expected, 0);
                self.write_chunk(index, plain, old_seq)?;
            } else {
                self.write_chunk(index, vec![0u8; expected], None)?;
            }
        }
        self.size = new_size;
        Ok(())
    }
}

/// An open encrypted file handle.
///
/// Multiple handles opened on the same path share one [`FileState`] (and one
/// per-file mutex), so concurrent writes and truncations are serialized and
/// cached chunks stay coherent. The handle must be dropped (or [`close`]ed) to
/// release the file; dropping the last handle of a lazily deleted file removes
/// its ciphertext.
pub struct FileHandle {
    inner: Arc<RepoInner>,
    state: Option<Arc<Mutex<FileState>>>,
    path_key: Arc<Mutex<PlainRelPath>>,
    readable: bool,
    writable: bool,
    append: bool,
}

impl FileHandle {
    /// Current plaintext path (tracks renames while the handle is open).
    pub fn path(&self) -> PlainRelPath {
        self.path_key
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut FileState) -> Result<T>) -> Result<T> {
        let Some(state) = &self.state else {
            return Err(Error::InvalidArgument("file handle is closed"));
        };
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Read up to `buf.len()` plaintext bytes starting at `offset`.
    ///
    /// Returns the number of bytes read (0 at EOF).
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if !self.readable {
            return Err(Error::PermissionDenied("file was not opened for reading"));
        }
        self.with_state(|state| state.read_at(offset, buf))
    }

    /// Write `data` at `offset` (or at EOF when opened with `append`).
    ///
    /// Writing beyond the current end zero-fills the gap.
    pub fn write_at(&self, offset: u64, data: &[u8]) -> Result<usize> {
        if !self.writable {
            return Err(Error::PermissionDenied("file was not opened for writing"));
        }
        self.with_state(|state| {
            let effective_offset = if self.append { state.size } else { offset };
            state.write_at(effective_offset, data)
        })
    }

    /// Read the entire plaintext file from offset 0.
    pub fn read_to_end(&self) -> Result<Vec<u8>> {
        if !self.readable {
            return Err(Error::PermissionDenied("file was not opened for reading"));
        }
        self.with_state(|state| {
            let size = usize::try_from(state.size).map_err(|_| Error::FileTooLarge)?;
            let mut buf = vec![0u8; size];
            let read = state.read_at(0, &mut buf)?;
            buf.truncate(read);
            Ok(buf)
        })
    }

    /// Current plaintext size in bytes.
    pub fn size(&self) -> Result<u64> {
        self.with_state(|state| Ok(state.size))
    }

    /// Truncate or zero-extend the file to `size` bytes.
    pub fn set_len(&self, size: u64) -> Result<()> {
        if !self.writable {
            return Err(Error::PermissionDenied("file was not opened for writing"));
        }
        self.with_state(|state| state.set_len(size))
    }

    /// Flush file data to disk (`fsync`-equivalent for data).
    pub fn flush(&self) -> Result<()> {
        self.with_state(|state| state.file.sync_data().map_err(Error::Io))
    }

    /// Flush file data and metadata to disk.
    pub fn sync_all(&self) -> Result<()> {
        self.with_state(|state| state.file.sync_all().map_err(Error::Io))
    }

    /// Best-effort metadata snapshot for VFS attribute caching.
    pub fn modified_time(&self) -> Result<Option<SystemTime>> {
        self.with_state(|state| Ok(state.file.metadata().ok().and_then(|m| m.modified().ok())))
    }

    fn release(&mut self) -> Result<()> {
        let Some(state) = self.state.take() else {
            return Ok(());
        };
        drop(state);
        let key = self
            .path_key
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.inner.on_handle_dropped(&key)
    }

    /// Close the handle, propagating any deferred-deletion cleanup error.
    pub fn close(mut self) -> Result<()> {
        self.release()
    }
}

impl Drop for FileHandle {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

impl VaultRepo {
    /// Open (and optionally create/truncate) an encrypted file.
    pub fn open_file(&self, path: &PlainRelPath, options: OpenOptions) -> Result<FileHandle> {
        options.validate()?;
        if path.is_root() {
            return Err(Error::IsADirectory);
        }
        let mac_key = self.inner.session.subkeys().mac_key();
        let content_key = self.inner.session.subkeys().content_key();
        let _guard = self.inner.tree_write();

        let key = path.to_string();
        if self.inner.is_pending_delete(&key) {
            if options.create || options.create_new {
                return Err(Error::AlreadyExists);
            }
            return Err(Error::NotFound);
        }

        let entry = self.resolve_entry_locked(path)?;
        let existing_md = match std::fs::symlink_metadata(&entry.cipher_abs) {
            Ok(md) => Some(md),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(map_io(err)),
        };

        let (state_arc, path_arc) = if let Some(md) = existing_md {
            if md.file_type().is_symlink() {
                return Err(Error::Unsupported("symbolic links are not supported"));
            }
            if md.is_dir() {
                return Err(Error::IsADirectory);
            }
            if !md.is_file() {
                return Err(Error::Unsupported("unexpected entry type"));
            }
            if options.create_new {
                return Err(Error::AlreadyExists);
            }
            let existing_record = {
                let open = self
                    .inner
                    .open_files
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                open.get(&key).and_then(|record| {
                    record
                        .state
                        .upgrade()
                        .map(|state| (state, record.path.clone()))
                })
            };
            if let Some(record) = existing_record {
                record
            } else {
                let file = FsOpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&entry.cipher_abs)
                    .map_err(map_io)?;
                let state = FileState::from_existing(file, content_key, mac_key)?;
                let state_arc = Arc::new(Mutex::new(state));
                let path_arc = Arc::new(Mutex::new(path.clone()));
                self.inner
                    .insert_open_record(key.clone(), &state_arc, path_arc.clone());
                (state_arc, path_arc)
            }
        } else {
            if !(options.create || options.create_new) {
                return Err(Error::NotFound);
            }
            let mut fs_options = FsOpenOptions::new();
            fs_options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                fs_options.mode(0o600);
            }
            let mut file = match fs_options.open(&entry.cipher_abs) {
                Ok(file) => file,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(Error::AlreadyExists)
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Err(Error::NotFound)
                }
                Err(err) => return Err(map_io(err)),
            };
            let mut file_id = [0u8; 16];
            OsRng.fill_bytes(&mut file_id);
            let header_bytes = encode_header(mac_key, &file_id, DEFAULT_CHUNK_EXP)?;
            std::io::Write::write_all(&mut file, &header_bytes).map_err(Error::Io)?;
            file.sync_data().map_err(Error::Io)?;
            let header = parse_header(mac_key, &header_bytes)?;
            let state = FileState::new_created(file, content_key, mac_key, header);
            let state_arc = Arc::new(Mutex::new(state));
            let path_arc = Arc::new(Mutex::new(path.clone()));
            self.inner
                .insert_open_record(key.clone(), &state_arc, path_arc.clone());
            (state_arc, path_arc)
        };

        if options.truncate {
            let mut guard = state_arc.lock().unwrap_or_else(|e| e.into_inner());
            guard.set_len(0)?;
        }

        Ok(FileHandle {
            inner: self.inner.clone(),
            state: Some(state_arc),
            path_key: path_arc,
            readable: options.read,
            writable: options.write,
            append: options.append,
        })
    }

    /// Create a brand-new file (fails if it already exists).
    pub fn create_file(&self, path: &PlainRelPath) -> Result<FileHandle> {
        self.open_file(
            path,
            OpenOptions {
                read: true,
                write: true,
                create_new: true,
                ..OpenOptions::default()
            },
        )
    }

    /// Convenience: read an entire file into memory.
    pub fn read_file(&self, path: &PlainRelPath) -> Result<Vec<u8>> {
        let handle = self.open_file(path, OpenOptions::read_only())?;
        handle.read_to_end()
    }

    /// Convenience: create/overwrite a file with `data` and sync it.
    pub fn write_file(&self, path: &PlainRelPath, data: &[u8]) -> Result<()> {
        let handle = self.open_file(
            path,
            OpenOptions {
                write: true,
                create: true,
                truncate: true,
                ..OpenOptions::default()
            },
        )?;
        handle.write_at(0, data)?;
        handle.sync_all()?;
        Ok(())
    }
}

fn map_io(err: std::io::Error) -> Error {
    match err.kind() {
        std::io::ErrorKind::NotFound => Error::NotFound,
        std::io::ErrorKind::AlreadyExists => Error::AlreadyExists,
        std::io::ErrorKind::PermissionDenied => {
            Error::PermissionDenied("filesystem permission denied")
        }
        _ => Error::Io(err),
    }
}

fn map_header_io(err: std::io::Error) -> Error {
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        Error::CorruptFile("truncated file header")
    } else {
        Error::Io(err)
    }
}

fn map_chunk_io(err: std::io::Error) -> Error {
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        Error::CorruptFile("truncated encrypted file")
    } else {
        map_io(err)
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.read_at(&mut buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short read",
            ));
        }
        done += n;
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.seek_read(&mut buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short read",
            ));
        }
        done += n;
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(file: &File, offset: u64, buf: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.write_at(&buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "write returned zero",
            ));
        }
        done += n;
    }
    Ok(())
}

#[cfg(windows)]
fn write_all_at(file: &File, offset: u64, buf: &[u8]) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.seek_write(&buf[done..], offset + done as u64)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "write returned zero",
            ));
        }
        done += n;
    }
    Ok(())
}

// Silence unused import warning on platforms where OpenOptions::new is only
// used through FsOpenOptions in tests.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_options_validation() {
        assert!(OpenOptions::default().validate().is_err());
        assert!(OpenOptions::read_only().validate().is_ok());
        assert!(OpenOptions::write_only().validate().is_ok());
        assert!(OpenOptions {
            read: true,
            write: false,
            truncate: true,
            ..OpenOptions::default()
        }
        .validate()
        .is_err());
        assert!(OpenOptions {
            read: false,
            write: true,
            create: true,
            ..OpenOptions::default()
        }
        .validate()
        .is_ok());
    }

    #[test]
    fn legacy_v1_file_is_upgraded_in_place_on_first_write() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("legacy.fbx");
        let content_key = [0x11u8; 32];
        let mac_key = [0x22u8; 32];
        let file_id = [0x33u8; 16];
        let header =
            crate::format::header::encode_header_v1(&mac_key, &file_id, DEFAULT_CHUNK_EXP).unwrap();
        let prefix: [u8; 24] = header[..24].try_into().unwrap();
        let plaintext = b"legacy hello";
        let chunk = crate::format::chunk::encrypt_chunk_version(
            1,
            &content_key,
            &file_id,
            &prefix,
            0,
            0x1234_5678,
            plaintext,
        )
        .unwrap();
        {
            use std::io::Write as _;
            let mut file = FsOpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            file.write_all(&header).unwrap();
            file.write_all(&chunk).unwrap();
        }

        let file = FsOpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut state = FileState::from_existing(file, &content_key, &mac_key).unwrap();
        assert_eq!(state.header.format_version(), LEGACY_FORMAT_VERSION);
        let mut buf = [0u8; 12];
        assert_eq!(state.read_at(0, &mut buf).unwrap(), 12);
        assert_eq!(&buf, plaintext);

        // First write must transparently rewrite chunks/header into v2.
        assert_eq!(state.write_at(0, b"NEW").unwrap(), 3);
        assert_eq!(state.header.format_version(), FORMAT_VERSION);
        let mut buf = [0u8; 12];
        assert_eq!(state.read_at(0, &mut buf).unwrap(), 12);
        assert_eq!(&buf, b"NEWacy hello");
        drop(state);

        let raw = std::fs::read(&path).unwrap();
        assert_eq!(&raw[..4], b"FBX2");
        assert_eq!(raw[4], FORMAT_VERSION);

        // Reopening the upgraded file reads the updated plaintext.
        let file = FsOpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut state = FileState::from_existing(file, &content_key, &mac_key).unwrap();
        let mut buf = [0u8; 12];
        assert_eq!(state.read_at(0, &mut buf).unwrap(), 12);
        assert_eq!(&buf, b"NEWacy hello");
    }

    #[test]
    fn chunk_cache_lru_and_invalidation() {
        let mut cache = ChunkCache::new(2);
        cache.insert(0, Some(1), vec![1u8; 10]);
        cache.insert(1, Some(2), vec![2u8; 10]);
        // Touch 0 so 1 becomes the least recently used.
        let (seq, data) = cache.get(0).unwrap();
        assert_eq!(seq, Some(1));
        assert_eq!(data, vec![1u8; 10]);
        cache.insert(2, Some(3), vec![3u8; 10]);
        assert!(cache.get(1).is_none());
        assert!(cache.get(0).is_some());
        assert!(cache.get(2).is_some());
        cache.invalidate_from(2);
        assert!(cache.get(2).is_none());
        assert!(cache.get(0).is_some());
        cache.clear();
        assert!(cache.get(0).is_none());
    }
}
