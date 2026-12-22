import type { ReactNode } from "react";

interface BadgeProps {
  tone?: "neutral" | "success" | "info" | "warning" | "danger";
  children: ReactNode;
  title?: string;
}

export function Badge({ tone = "neutral", children, title }: BadgeProps) {
  return (
    <span className={`badge badge-${tone}`} title={title}>
      {children}
    </span>
  );
}
