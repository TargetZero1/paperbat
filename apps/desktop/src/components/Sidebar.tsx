import React from "react";
import { ArrowDown, ArrowUp, RotateCw, Trash2, Save } from "lucide-react";

export interface OrganizedPageItem {
  id: string;
  sourcePage: number;
  rotateDelta: number;
}

interface Props {
  pages: OrganizedPageItem[];
  activeIndex: number;
  thumbnails: Record<number, string>;
  dirty: boolean;
  onSelect: (index: number) => void;
  onMove: (index: number, dir: -1 | 1) => void;
  onRotate: (index: number) => void;
  onDelete: (index: number) => void;
  onSaveOrganized: () => void;
}

export const Sidebar: React.FC<Props> = ({
  pages,
  activeIndex,
  thumbnails,
  dirty,
  onSelect,
  onMove,
  onRotate,
  onDelete,
  onSaveOrganized,
}) => {
  return (
    <aside className="sidebar">
      <div className="sidebar-header">
        <span>Pages ({pages.length})</span>
        {dirty && (
          <button
            type="button"
            className="btn btn-primary"
            style={{ padding: "3px 8px", fontSize: 11 }}
            onClick={onSaveOrganized}
          >
            <Save size={12} /> Save Order
          </button>
        )}
      </div>

      <div className="thumb-list">
        {pages.map((item, idx) => {
          const thumb = thumbnails[item.sourcePage];
          return (
            <div
              key={item.id}
              className={`thumb-card ${idx === activeIndex ? "active" : ""}`}
              onClick={() => onSelect(idx)}
            >
              <div className="thumb-preview">
                {thumb ? (
                  <img
                    src={thumb}
                    alt={`Page ${item.sourcePage}`}
                    style={{
                      transform: `rotate(${item.rotateDelta}deg)`,
                      transition: "transform 0.15s",
                    }}
                  />
                ) : (
                  <span style={{ color: "#888", fontSize: 11 }}>
                    Rendering…
                  </span>
                )}
              </div>
              <div className="thumb-footer">
                <span>
                  #{idx + 1}
                  {item.sourcePage !== idx + 1 ? ` (src ${item.sourcePage})` : ""}
                  {item.rotateDelta ? ` · ${item.rotateDelta}°` : ""}
                </span>
                <div
                  className="thumb-controls"
                  onClick={(e) => e.stopPropagation()}
                >
                  <button
                    type="button"
                    className="mini-btn"
                    title="Move up"
                    disabled={idx === 0}
                    onClick={() => onMove(idx, -1)}
                  >
                    <ArrowUp size={13} />
                  </button>
                  <button
                    type="button"
                    className="mini-btn"
                    title="Move down"
                    disabled={idx === pages.length - 1}
                    onClick={() => onMove(idx, 1)}
                  >
                    <ArrowDown size={13} />
                  </button>
                  <button
                    type="button"
                    className="mini-btn"
                    title="Rotate 90°"
                    onClick={() => onRotate(idx)}
                  >
                    <RotateCw size={13} />
                  </button>
                  <button
                    type="button"
                    className="mini-btn"
                    title="Remove page"
                    disabled={pages.length <= 1}
                    onClick={() => onDelete(idx)}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </aside>
  );
};
