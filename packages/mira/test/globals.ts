export const encoded: string = btoa("Mira");
export const decoded: string = atob(encoded);
export const queued: void = queueMicrotask(() => console.log(decoded));

const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false });
export const chunk: string = decoder.decode(new Uint8Array(), { stream: true }) + decoder.decode();
export const options: TextDecoderOptions = { fatal: decoder.fatal, ignoreBOM: decoder.ignoreBOM };
