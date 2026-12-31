export function isDocxAttachment(mime: string | null, filename: string): boolean {
  return (
    filename.toLowerCase().endsWith('.docx') ||
    /^application\/vnd\.openxmlformats-officedocument\.wordprocessingml\.document(?:\s*;|$)/i.test(
      mime ?? ''
    )
  );
}
