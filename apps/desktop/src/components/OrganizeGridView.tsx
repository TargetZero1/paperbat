import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Check,
  CheckSquare,
  Copy,
  FileOutput,
  FilePlus,
  FileText,
  LayoutGrid,
  Plus,
  RotateCcw,
  RotateCw,
  Save,
  Square,
  Trash2,
  X,
} from "lucide-react";

export interface OrganizeGridItem {
  id: string;
  sourcePage: number;
  rotateDelta: number;
}

export interface OrganizeGridViewProps {
  pages: OrganizeGridItem[];
  thumbnails: Record<number, string>;
  onReorder: (nextPages: OrganizeGridItem[]) => void;
  onInsertBlankAfter: (afterPage1Based: number) => void;
  onExtractSelected: (pageNumbers: number[]) => void;
  onSave: () => void;
  onClose: () => void;
}

function normalizeRotation(deg: number): number {
  const mod = deg % 360;
  return mod < 0 ? mod + 360 : mod;
}

export const OrganizeGridView: React.FC<OrganizeGridViewProps> = ({
  pages,
  thumbnails,
  onReorder,
  onInsertBlankAfter,
  onExtractSelected,
  onSave,
  onClose,
}) => {
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [lastClickedIndex, setLastClickedIndex] = useState<number | null>(null);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dragOverIndex, setDragOverIndex] = useState<number | null>(null);
  const [cardSize, setCardSize] = useState<number>(195);

  // Prune selection if pages change externally
  useEffect(() => {
    const valid = new Set(pages.map((p) => p.id));
    setSelectedIds((prev) => {
      let changed = false;
      const next = new Set<string>();
      for (const id of prev) {
        if (valid.has(id)) {
          next.add(id);
        } else {
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [pages]);

  // Escape closes overlay
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const selectedCount = selectedIds.size;

  const selectedSourcePages = useMemo(() => {
    return pages
      .filter((p) => selectedIds.has(p.id))
      .map((p) => p.sourcePage);
  }, [pages, selectedIds]);

  const handleCardClick = (index: number, id: string, e: React.MouseEvent) => {
    if (e.shiftKey && lastClickedIndex !== null) {
      const start = Math.min(lastClickedIndex, index);
      const end = Math.max(lastClickedIndex, index);
      setSelectedIds((prev) => {
        const next = new Set(prev);
        for (let i = start; i <= end; i += 1) {
          const item = pages[i];
          if (item) next.add(item.id);
        }
        return next;
      });
    } else {
      setSelectedIds((prev) => {
        const next = new Set(prev);
        if (next.has(id)) {
          next.delete(id);
        } else {
          next.add(id);
        }
        return next;
      });
    }
    setLastClickedIndex(index);
  };

  const selectAll = () => {
    setSelectedIds(new Set(pages.map((p) => p.id)));
  };

  const clearSelection = () => {
    setSelectedIds(new Set());
  };

  const selectParity = (odd: boolean) => {
    const next = new Set<string>();
    pages.forEach((p, idx) => {
      const pageNum1 = idx + 1;
      if (odd ? pageNum1 % 2 === 1 : pageNum1 % 2 === 0) {
        next.add(p.id);
      }
    });
    setSelectedIds(next);
  };

  const movePage = (fromIndex: number, toIndex: number) => {
    if (
      fromIndex === toIndex ||
      fromIndex < 0 ||
      toIndex < 0 ||
      fromIndex >= pages.length ||
      toIndex >= pages.length
    ) {
      return;
    }
    const next = [...pages];
    const [moved] = next.splice(fromIndex, 1);
    next.splice(toIndex, 0, moved);
    onReorder(next);
  };

  const rotateAt = (index: number, delta: number) => {
    const next = pages.map((p, i) =>
      i === index
        ? { ...p, rotateDelta: normalizeRotation(p.rotateDelta + delta) }
        : p
    );
    onReorder(next);
  };

  const rotateSelected = (delta: number) => {
    if (selectedCount === 0) return;
    const next = pages.map((p) =>
      selectedIds.has(p.id)
        ? { ...p, rotateDelta: normalizeRotation(p.rotateDelta + delta) }
        : p
    );
    onReorder(next);
  };

  const duplicateAt = (index: number) => {
    const item = pages[index];
    if (!item) return;
    const copy: OrganizeGridItem = {
      ...item,
      id: `${item.id}-dup-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    };
    const next = [...pages];
    next.splice(index + 1, 0, copy);
    onReorder(next);
  };

  const duplicateSelected = () => {
    if (selectedCount === 0) return;
    const stamp = Date.now();
    const next: OrganizeGridItem[] = [];
    pages.forEach((p, idx) => {
      next.push(p);
      if (selectedIds.has(p.id)) {
        next.push({
          ...p,
          id: `${p.id}-dup-${stamp}-${idx}`,
        });
      }
    });
    onReorder(next);
  };

  const deleteAt = (index: number) => {
    if (pages.length <= 1) return;
    const removed = pages[index];
    const next = pages.filter((_, i) => i !== index);
    if (removed) {
      setSelectedIds((prev) => {
        const s = new Set(prev);
        s.delete(removed.id);
        return s;
      });
    }
    onReorder(next);
  };

  const deleteSelected = () => {
    if (selectedCount === 0) return;
    const remaining = pages.filter((p) => !selectedIds.has(p.id));
    if (remaining.length === 0) return;
    setSelectedIds(new Set());
    onReorder(remaining);
  };

  const handleDragStart = (index: number, e: React.DragEvent<HTMLDivElement>) => {
    setDragIndex(index);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", String(index));
  };

  const handleDragOver = (index: number, e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    if (dragOverIndex !== index) {
      setDragOverIndex(index);
    }
  };

  const handleDrop = (targetIndex: number, e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    const sourceIndex = dragIndex;
    setDragIndex(null);
    setDragOverIndex(null);
    if (sourceIndex !== null && sourceIndex !== targetIndex) {
      movePage(sourceIndex, targetIndex);
    }
  };

  const handleDragEnd = () => {
    setDragIndex(null);
    setDragOverIndex(null);
  };

  const canDeleteSelected = selectedCount > 0 && pages.length - selectedCount >= 1;

  return (
    <div
      className="organize-overlay"
      role="dialog"
      aria-modal="true"
      aria-label="Organize Pages Grid"
    >
      <header className="organize-topbar">
        <div className="organize-topbar-left">
          <LayoutGrid size={18} color="var(--blue)" />
          <h2>Organize Pages</h2>
          <span className="organize-badge">
            {pages.length} page{pages.length === 1 ? "" : "s"}
          </span>
          {selectedCount > 0 && (
            <span className="organize-badge accent">
              {selectedCount} selected
            </span>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button type="button" className="btn btn-primary" onClick={onSave}>
            <Save size={14} /> Save Organized PDF
          </button>
          <button
            type="button"
            className="btn"
            onClick={onClose}
            title="Close Organize Pages (Esc)"
          >
            <X size={14} /> Close
          </button>
        </div>
      </header>

      <div className="organize-toolbar">
        <div className="organize-toolbar-group">
          <button
            type="button"
            className="btn btn-sm btn-square"
            onClick={selectedCount === pages.length ? clearSelection : selectAll}
          >
            {selectedCount === pages.length ? (
              <>
                <Square size={13} /> Clear
              </>
            ) : (
              <>
                <CheckSquare size={13} /> Select All
              </>
            )}
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square"
            onClick={() => selectParity(true)}
          >
            Odd
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square"
            onClick={() => selectParity(false)}
          >
            Even
          </button>

          <div className="organize-divider" />

          <button
            type="button"
            className="btn btn-sm btn-square"
            disabled={selectedCount === 0}
            onClick={() => rotateSelected(-90)}
            title="Rotate selected 90° counter-clockwise"
          >
            <RotateCcw size={13} /> Rotate Left
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square"
            disabled={selectedCount === 0}
            onClick={() => rotateSelected(90)}
            title="Rotate selected 90° clockwise"
          >
            <RotateCw size={13} /> Rotate Right
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square"
            disabled={selectedCount === 0}
            onClick={duplicateSelected}
            title="Duplicate selected pages"
          >
            <Copy size={13} /> Duplicate
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square"
            disabled={selectedCount === 0}
            onClick={() => onExtractSelected(selectedSourcePages)}
            title="Extract selected pages to a new PDF"
          >
            <FileOutput size={13} /> Extract Selected
          </button>
          <button
            type="button"
            className="btn btn-sm btn-square btn-danger"
            disabled={!canDeleteSelected}
            onClick={deleteSelected}
            title={
              selectedCount > 0 && !canDeleteSelected
                ? "At least 1 page must remain"
                : "Delete selected pages"
            }
          >
            <Trash2 size={13} /> Delete
          </button>

          <div className="organize-divider" />

          <button
            type="button"
            className="btn btn-sm btn-square"
            onClick={() => onInsertBlankAfter(pages.length)}
            title="Append a blank page at the end"
          >
            <FilePlus size={13} /> Add Blank Page
          </button>
        </div>

        <div className="organize-toolbar-group" style={{ fontSize: 12, color: "var(--text-muted)" }}>
          <span>Drag cards to reorder · Shift+Click to multi-select</span>
          <div className="organize-divider" />
          <label
            htmlFor="org-thumb-size"
            style={{ display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer" }}
          >
            <span>Zoom</span>
            <input
              id="org-thumb-size"
              type="range"
              className="sig-slider"
              min={140}
              max={280}
              step={10}
              value={cardSize}
              onChange={(e) => setCardSize(Number(e.target.value))}
            />
          </label>
        </div>
      </div>

      <div className="organize-scroll">
        <div
          className="organize-grid"
          style={{ ["--org-card-min" as string]: `${cardSize}px` }}
        >
          {pages.map((item, index) => {
            const isSelected = selectedIds.has(item.id);
            const isDragging = dragIndex === index;
            const isDragOver = dragOverIndex === index && dragIndex !== index;
            const thumb = thumbnails[item.sourcePage];
            const rot = normalizeRotation(item.rotateDelta);

            return (
              <div key={item.id} className="organize-slot">
                <div
                  draggable
                  onDragStart={(e) => handleDragStart(index, e)}
                  onDragOver={(e) => handleDragOver(index, e)}
                  onDrop={(e) => handleDrop(index, e)}
                  onDragEnd={handleDragEnd}
                  onClick={(e) => handleCardClick(index, item.id, e)}
                  className={`organize-card ${isSelected ? "selected" : ""} ${
                    isDragging ? "dragging" : ""
                  } ${isDragOver ? "drag-over" : ""}`}
                >
                  <div className="organize-thumb-wrap">
                    <span className="organize-check" aria-hidden="true">
                      <Check size={13} strokeWidth={3} />
                    </span>

                    {rot !== 0 && (
                      <span className="organize-rotate-pill">{rot}°</span>
                    )}

                    {thumb ? (
                      <img
                        src={thumb}
                        alt={`Page ${index + 1}`}
                        style={{
                          transform: rot !== 0 ? `rotate(${rot}deg)` : undefined,
                        }}
                      />
                    ) : (
                      <div className="organize-thumb-placeholder">
                        <FileText size={26} />
                        <span>Page {item.sourcePage}</span>
                      </div>
                    )}
                  </div>

                  <div
                    className="organize-card-actions"
                    onClick={(e) => e.stopPropagation()}
                  >
                    <button
                      type="button"
                      className="mini-btn"
                      disabled={index === 0}
                      onClick={() => movePage(index, index - 1)}
                      title="Move left"
                      aria-label={`Move page ${index + 1} left`}
                    >
                      <ArrowLeft size={13} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      disabled={index === pages.length - 1}
                      onClick={() => movePage(index, index + 1)}
                      title="Move right"
                      aria-label={`Move page ${index + 1} right`}
                    >
                      <ArrowRight size={13} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      onClick={() => rotateAt(index, -90)}
                      title="Rotate 90° CCW"
                      aria-label={`Rotate page ${index + 1} left`}
                    >
                      <RotateCcw size={13} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      onClick={() => rotateAt(index, 90)}
                      title="Rotate 90° CW"
                      aria-label={`Rotate page ${index + 1} right`}
                    >
                      <RotateCw size={13} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      onClick={() => duplicateAt(index)}
                      title="Duplicate page"
                      aria-label={`Duplicate page ${index + 1}`}
                    >
                      <Copy size={13} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn danger"
                      disabled={pages.length <= 1}
                      onClick={() => deleteAt(index)}
                      title="Delete page"
                      aria-label={`Delete page ${index + 1}`}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>

                  <div className="organize-card-footer">
                    <span className="organize-page-num">Page {index + 1}</span>
                    {item.sourcePage !== index + 1 && (
                      <span className="organize-page-origin">
                        orig. p.{item.sourcePage}
                      </span>
                    )}
                  </div>
                </div>

                <button
                  type="button"
                  className="organize-insert-btn"
                  onClick={() => onInsertBlankAfter(index + 1)}
                  title={`Insert blank page after page ${index + 1}`}
                  aria-label={`Insert blank page after page ${index + 1}`}
                >
                  <Plus size={13} />
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};
