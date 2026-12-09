import React, { useCallback, useEffect, useRef, useState } from "react";
import { PenTool, Type, Undo2, Trash2, X } from "lucide-react";

export interface SignatureModalProps {
  open: boolean;
  onClose: () => void;
  onConfirm: (pngDataUrl: string) => void;
}

type SigMode = "draw" | "type";

interface StrokePoint {
  x: number;
  y: number;
}

interface DrawStroke {
  points: StrokePoint[];
  color: string;
  width: number;
}

interface TypeStyleDef {
  id: "script" | "serif" | "calligraphy";
  label: string;
  fontFamily: string;
  fontStyle: string;
  fontWeight: string;
  baseSize: number;
}

const INK_COLORS: Array<{ hex: string; name: string }> = [
  { hex: "#12266e", name: "Deep Navy" },
  { hex: "#111111", name: "Jet Black" },
  { hex: "#b91c1c", name: "Crimson" },
  { hex: "#0f5132", name: "Forest Green" },
];

const TYPE_STYLES: TypeStyleDef[] = [
  {
    id: "script",
    label: "Classic Script",
    fontFamily: '"Segoe Script", "Brush Script MT", "Snell Roundhand", "Apple Chancery", cursive',
    fontStyle: "normal",
    fontWeight: "400",
    baseSize: 98,
  },
  {
    id: "serif",
    label: "Executive Serif",
    fontFamily: '"Palatino Linotype", "Book Antiqua", Georgia, "Times New Roman", serif',
    fontStyle: "italic",
    fontWeight: "400",
    baseSize: 102,
  },
  {
    id: "calligraphy",
    label: "Modern Ink",
    fontFamily: '"Lucida Handwriting", "Bradley Hand", "Segoe Print", cursive',
    fontStyle: "italic",
    fontWeight: "600",
    baseSize: 90,
  },
];

const CANVAS_W = 960;
const CANVAS_H = 360;

function renderStrokes(ctx: CanvasRenderingContext2D, strokes: DrawStroke[]) {
  ctx.clearRect(0, 0, CANVAS_W, CANVAS_H);
  for (const stroke of strokes) {
    if (stroke.points.length === 0) continue;
    ctx.save();
    ctx.strokeStyle = stroke.color;
    ctx.fillStyle = stroke.color;
    ctx.lineWidth = stroke.width;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    if (stroke.points.length === 1) {
      const p = stroke.points[0];
      ctx.beginPath();
      ctx.arc(p.x, p.y, stroke.width * 0.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.restore();
      continue;
    }

    ctx.beginPath();
    ctx.moveTo(stroke.points[0].x, stroke.points[0].y);
    for (let i = 1; i < stroke.points.length - 1; i += 1) {
      const curr = stroke.points[i];
      const next = stroke.points[i + 1];
      const midX = (curr.x + next.x) * 0.5;
      const midY = (curr.y + next.y) * 0.5;
      ctx.quadraticCurveTo(curr.x, curr.y, midX, midY);
    }
    const last = stroke.points[stroke.points.length - 1];
    ctx.lineTo(last.x, last.y);
    ctx.stroke();
    ctx.restore();
  }
}

export const SignatureModal: React.FC<SignatureModalProps> = ({
  open,
  onClose,
  onConfirm,
}) => {
  const drawCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const typeCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const drawingRef = useRef(false);
  const strokesRef = useRef<DrawStroke[]>([]);

  const [mode, setMode] = useState<SigMode>("draw");
  const [inkColor, setInkColor] = useState("#12266e");
  const [strokeWidth, setStrokeWidth] = useState(5);
  const [strokeCount, setStrokeCount] = useState(0);

  const [typedName, setTypedName] = useState("");
  const [styleId, setStyleId] = useState<TypeStyleDef["id"]>("script");

  const activeStyle =
    TYPE_STYLES.find((s) => s.id === styleId) ?? TYPE_STYLES[0];

  const redrawCanvas = useCallback(() => {
    const canvas = drawCanvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    renderStrokes(ctx, strokesRef.current);
  }, []);

  useEffect(() => {
    if (!open) return;
    strokesRef.current = [];
    setStrokeCount(0);
    const canvas = drawCanvasRef.current;
    if (canvas) {
      canvas.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
    }
  }, [open]);

  useEffect(() => {
    if (open && mode === "draw") {
      redrawCanvas();
    }
  }, [open, mode, redrawCanvas]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  const getPos = (e: React.PointerEvent<HTMLCanvasElement>): StrokePoint => {
    const rect = e.currentTarget.getBoundingClientRect();
    const scaleX = e.currentTarget.width / rect.width;
    const scaleY = e.currentTarget.height / rect.height;
    return {
      x: (e.clientX - rect.left) * scaleX,
      y: (e.clientY - rect.top) * scaleY,
    };
  };

  const onDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    drawingRef.current = true;
    const pt = getPos(e);
    const newStroke: DrawStroke = {
      points: [pt],
      color: inkColor,
      width: strokeWidth,
    };
    strokesRef.current = [...strokesRef.current, newStroke];
    setStrokeCount(strokesRef.current.length);
    redrawCanvas();
  };

  const onMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!drawingRef.current) return;
    const current = strokesRef.current[strokesRef.current.length - 1];
    if (!current) return;
    const pt = getPos(e);
    current.points.push(pt);
    redrawCanvas();
  };

  const onUp = () => {
    drawingRef.current = false;
  };

  const undoLastStroke = () => {
    if (strokesRef.current.length === 0) return;
    strokesRef.current = strokesRef.current.slice(0, -1);
    setStrokeCount(strokesRef.current.length);
    redrawCanvas();
  };

  const clear = () => {
    if (mode === "draw") {
      strokesRef.current = [];
      setStrokeCount(0);
      redrawCanvas();
    } else {
      setTypedName("");
    }
  };

  const renderTypedSignatureDataUrl = (): string | null => {
    const text = typedName.trim();
    if (!text) return null;
    const canvas = typeCanvasRef.current;
    if (!canvas) return null;
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;

    ctx.clearRect(0, 0, CANVAS_W, CANVAS_H);
    ctx.fillStyle = inkColor;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";

    // Auto-fit font size inside the high-DPI canvas width
    let fontSize = activeStyle.baseSize;
    const maxW = CANVAS_W - 88;
    while (fontSize > 34) {
      ctx.font = `${activeStyle.fontStyle} ${activeStyle.fontWeight} ${fontSize}px ${activeStyle.fontFamily}`;
      if (ctx.measureText(text).width <= maxW) break;
      fontSize -= 4;
    }

    ctx.font = `${activeStyle.fontStyle} ${activeStyle.fontWeight} ${fontSize}px ${activeStyle.fontFamily}`;
    ctx.fillText(text, CANVAS_W / 2, CANVAS_H / 2 + 8);
    return canvas.toDataURL("image/png");
  };

  const canConfirm =
    mode === "draw" ? strokeCount > 0 : typedName.trim().length > 0;

  const confirm = () => {
    if (!canConfirm) return;
    if (mode === "draw") {
      const canvas = drawCanvasRef.current;
      if (!canvas) return;
      onConfirm(canvas.toDataURL("image/png"));
      onClose();
      return;
    }

    const dataUrl = renderTypedSignatureDataUrl();
    if (!dataUrl) return;
    onConfirm(dataUrl);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label="Create Signature"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h3>Add Signature</h3>
          <button
            type="button"
            className="mini-btn"
            onClick={onClose}
            aria-label="Close signature modal"
          >
            <X size={16} />
          </button>
        </div>

        <p style={{ color: "var(--text-muted)", fontSize: 12, lineHeight: 1.45 }}>
          Draw with a mouse or stylus, or type your name. Paperbat embeds a native PDF soft-mask so the background stays 100% transparent.
        </p>

        <div className="sig-controls-row">
          <div className="sig-tabs" role="tablist" aria-label="Signature input mode">
            <button
              type="button"
              role="tab"
              aria-selected={mode === "draw"}
              className={`sig-tab ${mode === "draw" ? "active" : ""}`}
              onClick={() => setMode("draw")}
            >
              <PenTool size={13} /> Draw
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={mode === "type"}
              className={`sig-tab ${mode === "type" ? "active" : ""}`}
              onClick={() => setMode("type")}
            >
              <Type size={13} /> Type
            </button>
          </div>

          <div className="sig-swatch-group">
            <span style={{ fontSize: 12, color: "var(--text-muted)" }}>Ink:</span>
            {INK_COLORS.map((c) => (
              <button
                key={c.hex}
                type="button"
                className={`sig-swatch ${inkColor === c.hex ? "active" : ""}`}
                onClick={() => setInkColor(c.hex)}
                style={{ background: c.hex }}
                title={c.name}
                aria-label={`Ink color ${c.name}`}
              />
            ))}
          </div>
        </div>

        {mode === "draw" ? (
          <>
            <div className="sig-controls-row">
              <label className="sig-thickness-group" htmlFor="sig-stroke-slider">
                <span>Thickness:</span>
                <input
                  id="sig-stroke-slider"
                  type="range"
                  className="sig-slider"
                  min={2}
                  max={10}
                  step={1}
                  value={strokeWidth}
                  onChange={(e) => setStrokeWidth(Number(e.target.value))}
                />
                <span
                  style={{
                    minWidth: 26,
                    color: "var(--text)",
                    fontWeight: 600,
                    fontSize: 11.5,
                  }}
                >
                  {strokeWidth}px
                </span>
              </label>

              <div style={{ display: "flex", gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm btn-square"
                  disabled={strokeCount === 0}
                  onClick={undoLastStroke}
                >
                  <Undo2 size={13} /> Undo
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-square"
                  disabled={strokeCount === 0}
                  onClick={clear}
                >
                  <Trash2 size={13} /> Clear
                </button>
              </div>
            </div>

            <div className="sig-canvas-wrap">
              <span className="sig-baseline-x" aria-hidden="true">
                ×
              </span>
              <div className="sig-baseline" aria-hidden="true" />
              <canvas
                ref={drawCanvasRef}
                width={CANVAS_W}
                height={CANVAS_H}
                className="sig-canvas"
                onPointerDown={onDown}
                onPointerMove={onMove}
                onPointerUp={onUp}
                onPointerLeave={onUp}
              />
            </div>
          </>
        ) : (
          <>
            <div>
              <input
                type="text"
                className="input"
                value={typedName}
                onChange={(e) => setTypedName(e.target.value)}
                placeholder="Type your full name (e.g. Alex Morgan)…"
                autoFocus
                onKeyDown={(e) => {
                  if (e.key === "Enter" && canConfirm) {
                    e.preventDefault();
                    confirm();
                  }
                }}
              />
            </div>

            <div className="sig-style-grid" role="radiogroup" aria-label="Signature font style">
              {TYPE_STYLES.map((st) => (
                <button
                  key={st.id}
                  type="button"
                  role="radio"
                  aria-checked={styleId === st.id}
                  className={`sig-style-btn ${styleId === st.id ? "active" : ""}`}
                  onClick={() => setStyleId(st.id)}
                >
                  <span
                    className="sig-style-sample"
                    style={{
                      fontFamily: st.fontFamily,
                      fontStyle: st.fontStyle,
                      fontWeight: st.fontWeight,
                      color: inkColor,
                    }}
                  >
                    {typedName.trim() || "Alex Morgan"}
                  </span>
                  <span className="sig-style-label">{st.label}</span>
                </button>
              ))}
            </div>

            <div className="sig-type-preview">
              <span className="sig-baseline-x" aria-hidden="true">
                ×
              </span>
              <div className="sig-baseline" aria-hidden="true" />
              <span
                className="sig-type-preview-text"
                style={{
                  fontFamily: activeStyle.fontFamily,
                  fontStyle: activeStyle.fontStyle,
                  fontWeight: activeStyle.fontWeight,
                  fontSize: 44,
                  color: typedName.trim() ? inkColor : "#cbd5e1",
                }}
              >
                {typedName.trim() || "Your signature preview"}
              </span>
            </div>

            {/* Offscreen transparent canvas used to render crisp PNG */}
            <canvas
              ref={typeCanvasRef}
              width={CANVAS_W}
              height={CANVAS_H}
              style={{ display: "none" }}
            />
          </>
        )}

        <div className="modal-actions">
          {mode === "type" && (
            <button
              type="button"
              className="btn"
              disabled={!typedName}
              onClick={clear}
            >
              Clear
            </button>
          )}
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!canConfirm}
            onClick={confirm}
          >
            Place on Page
          </button>
        </div>
      </div>
    </div>
  );
};
