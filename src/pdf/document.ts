import { getDocument, GlobalWorkerOptions } from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

GlobalWorkerOptions.workerSrc = workerUrl;

/** Both the viewer and the agent must decode the same composite fonts. */
export function loadPdf(data: ArrayBuffer) {
  // In development Vite serves the worker next to the installed CMaps.
  // Production uses only the maps included in the application.
  const cMapUrl = import.meta.env.DEV
    ? new URL("../cmaps/", new URL(workerUrl, document.baseURI)).href
    : import.meta.env.BASE_URL + "pdf-cmaps/";
  // The worker takes ownership of its input. Preserve the shared PDF buffer.
  return getDocument({ data: new Uint8Array(data.slice(0)), cMapUrl, cMapPacked: true });
}
