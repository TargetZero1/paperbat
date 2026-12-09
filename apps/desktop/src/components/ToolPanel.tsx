import React, { useState } from "react";
import {
  FilePlus2,
  Scissors,
  Minimize2,
  PenTool,
  Image as ImageIcon,
  FileText,
  Images,
} from "lucide-react";
import type { CompressPreset, PdfMetadata } from "../lib/api";

interface Props {
  meta: PdfMetadata;
  busy: boolean;
  extractedText: string | null;
  onMerge: () => void;
  onSplit: (pagesSpec: string) => void;
  onCompress: (preset: CompressPreset) => void;
  onOpenSignature: () => void;
  onExportImages: (format: "png" | "jpeg", dpi: number) => void;
  onImagesToPdf: () => void;
  onExtractText: () => void;
}

export const ToolPanel: React.FC<Props> = ({
  meta,
  busy,
  extractedText,
  onMerge,
  onSplit,
  onCompress,
  onOpenSignature,
  onExportImages,
  onImagesToPdf,
  onExtractText,
}) => {
  const [splitSpec, setSplitSpec] = useState(`1-${Math.min(2, meta.page_count)}`);
  const [preset, setPreset] = useState<CompressPreset>("balanced");
  const [exportFmt, setExportFmt] = useState<"png" | "jpeg">("png");

  return (
    <aside className="tool-panel">
      <div className="tool-card">
        <h3>
          <PenTool size={15} /> Sign / Stamp PDF
        </h3>
        <p>Draw a transparent signature and place it directly on the current page.</p>
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy}
          onClick={onOpenSignature}
        >
          Draw Signature
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <Minimize2 size={15} /> Compress PDF
        </h3>
        <p>Downsamples large embedded images & compacts streams 100% offline.</p>
        <select
          className="select"
          value={preset}
          onChange={(e) => setPreset(e.target.value as CompressPreset)}
        >
          <option value="light">Light (High quality, 85% JPEG)</option>
          <option value="balanced">Balanced (Recommended, 68% JPEG)</option>
          <option value="extreme">Extreme (Smallest size, 45% JPEG)</option>
        </select>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => onCompress(preset)}
        >
          Compress & Save…
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <Scissors size={15} /> Split / Extract Pages
        </h3>
        <p>Use ranges like <code>1-3, 5</code> to extract pages into a new PDF.</p>
        <input
          className="input"
          value={splitSpec}
          onChange={(e) => setSplitSpec(e.target.value)}
          placeholder="1-3, 5"
        />
        <button
          type="button"
          className="btn"
          disabled={busy || !splitSpec.trim()}
          onClick={() => onSplit(splitSpec)}
        >
          Extract to PDF…
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <FilePlus2 size={15} /> Merge PDFs
        </h3>
        <p>Combine this file with other PDFs in one click.</p>
        <button type="button" className="btn" disabled={busy} onClick={onMerge}>
          Pick PDFs to Merge…
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <ImageIcon size={15} /> Export Pages to Images
        </h3>
        <select
          className="select"
          value={exportFmt}
          onChange={(e) => setExportFmt(e.target.value as "png" | "jpeg")}
        >
          <option value="png">PNG (Lossless, 150 DPI)</option>
          <option value="jpeg">JPEG (Compact, 150 DPI)</option>
        </select>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => onExportImages(exportFmt, 150)}
        >
          Export All Pages…
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <Images size={15} /> Images → PDF
        </h3>
        <p>Turn PNG, JPG, or WebP images into a clean multi-page PDF.</p>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={onImagesToPdf}
        >
          Pick Images…
        </button>
      </div>

      <div className="tool-card">
        <h3>
          <FileText size={15} /> Extract Text
        </h3>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={onExtractText}
        >
          Extract Document Text
        </button>
        {extractedText !== null && (
          <pre className="text-preview">
            {extractedText.trim() || "(No selectable text found on these pages)"}
          </pre>
        )}
      </div>
    </aside>
  );
};
