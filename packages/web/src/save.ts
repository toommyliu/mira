type SaveOptions = {
  suggestedName: string;
  types: { description: string; accept: Record<string, string[]> }[];
};

declare global {
  interface Window {
    showSaveFilePicker?: (options: SaveOptions) => Promise<FileSystemFileHandle>;
  }
}

const DOWNLOAD_MS = 60_000;

function download(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), DOWNLOAD_MS);
}

const cancelled = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

export async function saveText(name: string, text: string): Promise<void> {
  if (window.showSaveFilePicker === undefined) {
    download(name, text);
    return;
  }
  const file = await window
    .showSaveFilePicker({
      suggestedName: name,
      types: [{ description: "Text file", accept: { "text/plain": [".txt"] } }],
    })
    .catch((error: unknown) => {
      if (cancelled(error)) return null;
      throw error;
    });
  if (file === null) return;
  const writer = await file.createWritable();
  await writer.write(text);
  await writer.close();
}
