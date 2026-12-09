import React, { useRef } from "react";
import {
  ChevronLeft,
  ChevronRight,
  ZoomIn,
  ZoomOut,
  Check,
  X,
} from "lucide-react";
import type { NormalizedRect, RenderedPage } from "../lib/api";

interface Props {
  rendered: RenderedPage | null;
  loading: boolean;
  pageIndex: number;
  pageCount: number;
  rotationDelta: number;
  zoom: number;
  pendingSig: string | null;
  sigRect: NormalizedRect;
  onChangeZoom: (next: number) => void;
  onPrev: () => void;
  onNext: () => void;
  onUpdateSigRect: (rect: NormalizedRect) => void;
  onApplySignature: () => void;
  onCancelSignature: () => void;
}

export const PdfViewer: React.FC<Props> = ({
  rendered,
  loading,
  pageIndex,
  pageCount,
  rotationDelta,
  zoom,
  pendingSig,
  sigRect,
  onChangeZoom,
  onPrev,
  onNext,
  onUpdateSigRect,
  onApplySignature,
  onCancelSignature,
}) => {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const dragStartRef = useRef<{
    clientX: number;
    clientY: number;
    origX: number;
    origY: number;
  } | null>(null);

  const onSigPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    dragStartRef.current = {
      clientX: e.clientX,
      clientY: e.clientY,
      origX: sigRect.x,
      origY: sigRect.y,
    };
  };

  const onSigPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const start = dragStartRef.current;
    const stage = stageRef.current;
    if (!start || !stage) return;
    const bounds = stage.getBoundingClientRect();
    const dx = (e.clientX - start.clientX) / bounds.width;
    const dy = (e.clientY - start.clientY) / bounds.height;
    onUpdateSigRect({
      ...sigRect,
      x: Math.max(0, Math.min(1 - sigRect.width, start.origX + dx)),
      y: Math.max(0, Math.min(1 - sigRect.height, start.origY + dy)),
    });
  };

  const onSigPointerUp = () => {
    dragStartRef.current = null;
  };

  return (
    <main className="viewer-pane">
      <div className="viewer-toolbar">
        <button
          type="button"
          className="btn btn-icon"
          disabled={pageIndex <= 0}
          onClick={onPrev}
        >
          <ChevronLeft size={16} />
        </button>
        <span style={{ fontSize: 13, minWidth: 92, textAlign: "center" }}>
          Page {pageIndex + 1} / {pageCount}
        </span>
        <button
          type="button"
          className="btn btn-icon"
          disabled={pageIndex >= pageCount - 1}
          onClick={onNext}
        >
          <ChevronRight size={16} />
        </button>

        <span style={{ color: "var(--border)" }}>|</span>

        <button
          type="button"
          className="btn btn-icon"
          onClick={() => onChangeZoom(Math.max(0.5, Number((zoom - 0.25).toFixed(2))))}
        >
          <ZoomOut size={15} />
        </button>
        <span style={{ fontSize: 13, minWidth: 48, textAlign: "center" }}>
          {Math.round(zoom * 100)}%
        </span>
        <button
          type="button"
          className="btn btn-icon"
          onClick={() => onChangeZoom(Math.min(3.0, Number((zoom + 0.25).toFixed(2))))}
        >
          <ZoomIn size={15} />
        </button>

        {pendingSig && (
          <>
            <span style={{ color: "var(--border)" }}>|</span>
            <span style={{ fontSize: 12, color: "var(--accent)" }}>
              Drag signature to position:
            </span>
            <button
              type="button"
              className="btn btn-primary"
              style={{ padding: "5px 10px" }}
              onClick={onApplySignature}
            >
              <Check size={14} /> Stamp & Save PDF
            </button>
            <button
              type="button"
              className="btn"
              style={{ padding: "5px 8px" }}
              onClick={onCancelSignature}
            >
              <X size={14} />
            </button>
          </>
        )}
      </div>

      <div className="viewer-scroll">
        {loading && !rendered ? (
          <div style={{ color: "var(--muted)", marginTop: 80 }}>
            Rendering page via pure-Rust hayro…
          </div>
        ) : rendered ? (
          <div ref={stageRef} className="page-stage">
            <img
              className="page-img"
              src={rendered.data_url}
              alt={`PDF page ${rendered.page_number}`}
              style={{
                transform: rotationDelta ? `rotate(${rotationDelta}deg)` : undefined,
              }}
            />
            {pendingSig && (
              <div
                className="sig-overlay"
                style={{
                  left: `${sigRect.x * 100}%`,
                  top: `${sigRect.y * 100}%`,
                  width: `${sigRect.width * 100}%`,
                  height: `${sigRect.height * 100}%`,
                }}
                onPointerDown={onSigPointerDown}
                onPointerMove={onSigPointerMove}
                onPointerUp={onSigPointerUp}
              >
                <img src={pendingSig} alt="Signature preview" />
              </div>
            )}
          </div>
        ) : null}
      </div>
    </main>
  );
};
