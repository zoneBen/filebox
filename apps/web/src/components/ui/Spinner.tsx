export function Spinner({ label = "loading" }: { label?: string }) {
  return <span className="spinner" role="status" aria-label={label} />;
}
