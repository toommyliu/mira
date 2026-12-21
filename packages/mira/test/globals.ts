export const encoded: string = btoa("Mira");
export const decoded: string = atob(encoded);
export const queued: void = queueMicrotask(() => console.log(decoded));
