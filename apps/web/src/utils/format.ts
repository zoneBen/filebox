export function formatDate(iso: string, language: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  try {
    return new Intl.DateTimeFormat(language, {
      year: "numeric",
      month: "short",
      day: "numeric",
    }).format(date);
  } catch {
    return date.toLocaleDateString();
  }
}

export type PasswordStrengthLevel = "weak" | "medium" | "strong";

export function passwordStrength(password: string): {
  level: PasswordStrengthLevel;
  bars: 1 | 2 | 3;
} {
  if (password.length < 8) {
    return { level: "weak", bars: 1 };
  }
  let points = 1; // length >= 8
  if (password.length >= 12) points += 1;
  if (/[a-z]/.test(password) && /[A-Z]/.test(password)) points += 1;
  if (/\d/.test(password)) points += 1;
  if (/[^A-Za-z0-9]/.test(password)) points += 1;
  if (points <= 2) return { level: "weak", bars: 1 };
  if (points <= 3) return { level: "medium", bars: 2 };
  return { level: "strong", bars: 3 };
}

export function sanitizeFileName(value: string): string {
  return value.replace(/[^\w.-]+/g, "-").replace(/^-+|-+$/g, "") || "filebox";
}

export function formatBytes(bytes: number, language = "zh-CN"): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return "0 B";
  }
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const formatted = new Intl.NumberFormat(language, {
    maximumFractionDigits: unit === 0 ? 0 : 1,
    minimumFractionDigits: 0,
  }).format(value);
  return `${formatted} ${units[unit]}`;
}
