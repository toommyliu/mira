export function fitCount(row: {
  room: number;
  gap: number;
  fixed: number;
  more: number;
  widths: readonly number[];
}): number {
  const { room, gap, fixed, more, widths } = row;
  const all = widths.reduce((used, width) => used + gap + width, fixed);
  if (all <= room) return widths.length;
  let used = fixed + gap + more;
  const over = widths.findIndex((width) => (used += gap + width) > room);
  return over === -1 ? widths.length : over;
}
