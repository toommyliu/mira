export const parseJson = (text: string): unknown =>
  JSON.parse(text.startsWith("\uFEFF") ? text.slice(1) : text);
