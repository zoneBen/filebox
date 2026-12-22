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
