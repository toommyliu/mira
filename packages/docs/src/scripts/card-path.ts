type Point = Pick<PointerEvent, "clientX" | "clientY">;

export function cardPath(from: Point, card: Pick<DOMRect, "top" | "bottom" | "left" | "right">) {
  const edge = from.clientY < card.top ? card.top : card.bottom;
  const distance = edge - from.clientY;
  let progress = 0;
  return (at: Point) => {
    const dy = at.clientY - from.clientY;
    const fraction = dy / distance;
    if (!(fraction > 0 && fraction <= 1) || Math.abs(dy) + 4 < progress) return false;
    const left = from.clientX + (card.left - from.clientX) * fraction;
    const right = from.clientX + (card.right - from.clientX) * fraction;
    if (at.clientX < left - 4 || at.clientX > right + 4) return false;
    progress = Math.max(progress, Math.abs(dy));
    return true;
  };
}
