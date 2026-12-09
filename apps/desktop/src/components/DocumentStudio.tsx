import React, { useEffect, useRef, useState } from "react";
import {
  FileOutput,
  FileEdit,
  FilePlus2,
  Combine,
  Layers,
  PenTool,
  Minimize2,
  Lock,
  Unlock,
  EyeOff,
  Stamp,
  Droplets,
  FileText,
  MousePointer2,
  Highlighter,
  Type,
  Search,
  ChevronUp,
  ChevronDown,
  RotateCw,
  ZoomIn,
  ZoomOut,
  Info,
  X,
  Check,
  Save,
  ArrowUp,
  ArrowDown,
  Trash2,
  Scissors,
  Copy,
  MessageSquarePlus,
  Pencil,
  Crop,
  Hash,
  GitCompare,
  Sparkles,
  ShieldOff,
  Moon,
  Printer,
  Undo2,
  Redo2,
  Bookmark,
  ClipboardList,
  ShieldCheck,
  ImagePlus,
  FilePlus,
  SplitSquareVertical,
  Grid2x2,
  Download,
} from "lucide-react";
import {
  formatBytes,
  pdfApi,
  pickImages,
  pickMultiplePdfs,
  pickOpenPdf,
  pickOutputDir,
  pickSavePdf,
  pickSaveWithExt,
  pickSingleImage,
  type BookmarkItem,
  type CompareReport,
  type CompressPreset,
  type EditableImageBlock,
  type EditableTextBlock,
  type FormFieldInfo,
  type NormPoint,
  type NormalizedRect,
  type PageEditableContent,
  type PdfMetadata,
  type PdfSummary,
  type PreflightReport,
  type RenderedPage,
  type RgbColor,
  type SearchHit,
} from "../lib/api";
import { SignatureModal } from "./SignatureModal";
import { OrganizeGridView, type OrganizeGridItem } from "./OrganizeGridView";

export type StudioToolId =
  | null
  | "summary"
  | "export"
  | "edit"
  | "add_text"
  | "insert_image"
  | "combine"
  | "organize"
  | "burst"
  | "comment"
  | "draw"
  | "sign"
  | "forms"
  | "compress"
  | "crop"
  | "bates"
  | "watermark"
  | "stamp"
  | "compare"
  | "preflight"
  | "bookmarks"
  | "protect"
  | "unlock"
  | "redact"
  | "sanitize"
  | "text";

type QuickMode =
  | "select"
  | "edit_content"
  | "comment"
  | "highlight"
  | "draw"
  | "text"
  | "insert_image"
  | "sign"
  | "stamp"
  | "redact";

type RightDrawerTab =
  | null
  | "thumbnails"
  | "bookmarks"
  | "forms"
  | "preflight"
  | "metadata"
  | "summary"
  | "text"
  | "search";

interface Props {
  meta: PdfMetadata;
  initialTool?: StudioToolId;
  canUndo: boolean;
  canRedo: boolean;
  dirty: boolean;
  onPushSnapshot: (newWorkingPath: string) => Promise<void>;
  onUndo: () => Promise<void>;
  onRedo: () => Promise<void>;
  onSave: (saveAs: boolean) => Promise<void>;
  onStatus: (kind: "idle" | "ok" | "err", text: string) => void;
}

const STAMP_PRESETS: Array<{ label: string; color: RgbColor; css: string }> = [
  { label: "APPROVED", color: { r: 0.08, g: 0.58, b: 0.25 }, css: "#15803d" },
  { label: "CONFIDENTIAL", color: { r: 0.82, g: 0.12, b: 0.18 }, css: "#dc2626" },
  { label: "DRAFT", color: { r: 0.15, g: 0.38, b: 0.85 }, css: "#2563eb" },
  { label: "PAID", color: { r: 0.48, g: 0.22, b: 0.78 }, css: "#7c3aed" },
];

const TEXT_COLORS: Array<{ css: string; rgb: RgbColor }> = [
  { css: "#111111", rgb: { r: 0.07, g: 0.07, b: 0.08 } },
  { css: "#1d4ed8", rgb: { r: 0.11, g: 0.31, b: 0.85 } },
  { css: "#dc2626", rgb: { r: 0.86, g: 0.15, b: 0.15 } },
  { css: "#15803d", rgb: { r: 0.08, g: 0.5, b: 0.24 } },
];

export const DocumentStudio: React.FC<Props> = ({
  meta,
  initialTool = null,
  canUndo,
  canRedo,
  dirty,
  onPushSnapshot,
  onUndo,
  onRedo,
  onSave,
  onStatus,
}) => {
  const [leftOpen, setLeftOpen] = useState(true);
  const [activeTool, setActiveTool] = useState<StudioToolId>(initialTool);
  const [quickMode, setQuickMode] = useState<QuickMode>("select");
  const [rightTab, setRightTab] = useState<RightDrawerTab>(null);
  const [invertPageDark, setInvertPageDark] = useState(false);
  const [organizeGridOpen, setOrganizeGridOpen] = useState(false);

  // Pages & Render
  const [pages, setPages] = useState<OrganizeGridItem[]>(() =>
    meta.pages.map((p) => ({
      id: `pg-${p.page_number}-${Date.now()}`,
      sourcePage: p.page_number,
      rotateDelta: 0,
    }))
  );
  const [dirtyOrder, setDirtyOrder] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [zoom, setZoom] = useState(1.2);
  const [rendered, setRendered] = useState<RenderedPage | null>(null);
  const [loadingPage, setLoadingPage] = useState(false);
  const [thumbnails, setThumbnails] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);

  // Tool parameters
  const [splitSpec, setSplitSpec] = useState(`1-${Math.min(2, meta.page_count)}`);
  const [burstSize, setBurstSize] = useState(1);
  const [compressPreset, setCompressPreset] = useState<CompressPreset>("balanced");
  const [exportFormat, setExportFormat] = useState<"docx" | "md" | "html" | "png" | "jpeg">("docx");
  const [passwordInput, setPasswordInput] = useState("");
  const [watermarkText, setWatermarkText] = useState("CONFIDENTIAL");
  const [watermarkOpacity, setWatermarkOpacity] = useState(0.2);
  const [cropMarginPct, setCropMarginPct] = useState(5);
  const [headerText, setHeaderText] = useState("");
  const [footerText, setFooterText] = useState("");
  const [includePageNums, setIncludePageNums] = useState(true);
  const [batesPrefix, setBatesPrefix] = useState("DOC-");

  // Interactive Overlays (Draggable + Corner Resizable!)
  const [sigModalOpen, setSigModalOpen] = useState(false);
  const [pendingSig, setPendingSig] = useState<string | null>(null);
  const [pendingInsertImage, setPendingInsertImage] = useState<string | null>(null);
  const [overlayRect, setOverlayRect] = useState<NormalizedRect>({
    x: 0.54,
    y: 0.72,
    width: 0.28,
    height: 0.09,
  });
  const [textDraft, setTextDraft] = useState("Reviewed by Paperbat");
  const [textSize, setTextSize] = useState(14);
  const [textPos, setTextPos] = useState({ x: 0.12, y: 0.15 });
  const [noteComment, setNoteComment] = useState("Please double-check this section.");
  const [notePos, setNotePos] = useState({ x: 0.2, y: 0.22 });
  const [stampIndex, setStampIndex] = useState(0);

  // Freehand ink drawing
  const [inkStrokes, setInkStrokes] = useState<NormPoint[][]>([]);
  const drawingInkRef = useRef(false);
  const [inkColor, setInkColor] = useState<{ css: string; rgb: RgbColor }>(TEXT_COLORS[2]);

  // Search, Summary, Compare, Bookmarks, Forms, Preflight & Text
  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<SearchHit[]>([]);
  const [extractedText, setExtractedText] = useState<string | null>(null);
  const [summary, setSummary] = useState<PdfSummary | null>(null);
  const [compareReport, setCompareReport] = useState<CompareReport | null>(null);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[] | null>(null);
  const [formFields, setFormFields] = useState<FormFieldInfo[] | null>(null);
  const [formDraft, setFormDraft] = useState<Record<string, string>>({});
  const [preflight, setPreflight] = useState<PreflightReport | null>(null);

  // True In-Place Edit Mode state (with inline floating popover!)
  const [editableContent, setEditableContent] = useState<PageEditableContent | null>(null);
  const [selectedTextBlock, setSelectedTextBlock] = useState<EditableTextBlock | null>(null);
  const [selectedImageBlock, setSelectedImageBlock] = useState<EditableImageBlock | null>(null);
  const [editBlockValue, setEditBlockValue] = useState("");
  const [editBlockFontSize, setEditBlockFontSize] = useState(12);
  const [editBlockBold, setEditBlockBold] = useState(false);
  const [editBlockColor, setEditBlockColor] = useState<{ css: string; rgb: RgbColor }>(TEXT_COLORS[0]);
  const [findTextVal, setFindTextVal] = useState("");
  const [replaceTextVal, setReplaceTextVal] = useState("");

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const pageJumpRef = useRef<HTMLInputElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const interactionRef = useRef<{
    kind: "move" | "resize";
    startX: number;
    startY: number;
    orig: NormalizedRect;
  } | null>(null);

  // Keep pages synced whenever a new snapshot arrives
  useEffect(() => {
    setPages(
      meta.pages.map((p) => ({
        id: `pg-${p.page_number}-${Date.now()}`,
        sourcePage: p.page_number,
        rotateDelta: 0,
      }))
    );
    setDirtyOrder(false);
    setActiveIndex((cur) => Math.min(cur, Math.max(0, meta.page_count - 1)));
    setThumbnails({});
    setExtractedText(null);
    setSummary(null);
    setBookmarks(null);
    setFormFields(null);
    setPreflight(null);
    setInkStrokes([]);
    setSplitSpec(`1-${Math.min(2, meta.page_count)}`);
  }, [meta.file_path, meta.page_count, meta.pages]);

  // React to initialTool routed from Home or AllToolsView
  useEffect(() => {
    if (!initialTool) return;
    setActiveTool(initialTool);
    setLeftOpen(true);
    if (initialTool === "organize") {
      setOrganizeGridOpen(true);
    } else if (initialTool === "sign") {
      setSigModalOpen(true);
    } else if (initialTool === "edit") {
      setQuickMode("edit_content");
    } else if (initialTool === "add_text") {
      setQuickMode("text");
    } else if (initialTool === "comment") {
      setQuickMode("comment");
    } else if (initialTool === "draw") {
      setQuickMode("draw");
    } else if (initialTool === "redact") {
      setQuickMode("redact");
      setOverlayRect({ x: 0.14, y: 0.3, width: 0.34, height: 0.05 });
    } else if (initialTool === "stamp") {
      setQuickMode("stamp");
      setOverlayRect({ x: 0.56, y: 0.12, width: 0.28, height: 0.075 });
    } else if (initialTool === "forms") {
      setRightTab("forms");
    } else if (initialTool === "bookmarks") {
      setRightTab("bookmarks");
    } else if (initialTool === "preflight") {
      setRightTab("preflight");
    } else if (initialTool === "summary") {
      setRightTab("summary");
    }
  }, [initialTool]);

  // Keyboard shortcuts (Ctrl+Z, Ctrl+Y, Ctrl+S, Ctrl+Shift+S, Ctrl+F, Ctrl+=/-, PageUp/Down, S/U/D/T/E/Esc)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const typing =
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.tagName === "SELECT";

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void onSave(e.shiftKey);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z" && !typing) {
        e.preventDefault();
        if (e.shiftKey) void onRedo();
        else void onUndo();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y" && !typing) {
        e.preventDefault();
        void onRedo();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchInputRef.current?.focus();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && (e.key === "=" || e.key === "+")) {
        e.preventDefault();
        setZoom((z) => Math.min(3.0, Number((z + 0.2).toFixed(2))));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "-") {
        e.preventDefault();
        setZoom((z) => Math.max(0.5, Number((z - 0.2).toFixed(2))));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "p") {
        e.preventDefault();
        window.print();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "d") {
        e.preventDefault();
        setRightTab((t) => (t === "metadata" ? null : "metadata"));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "n") {
        e.preventDefault();
        pageJumpRef.current?.focus();
        pageJumpRef.current?.select();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "r") {
        e.preventDefault();
        rotatePage(activeIndex);
        return;
      }
      if (e.key === "F4") {
        e.preventDefault();
        setLeftOpen((o) => !o);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "1") {
        e.preventDefault();
        setZoom(1.0);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "2") {
        e.preventDefault();
        setZoom(1.35);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "0") {
        e.preventDefault();
        setZoom(1.15);
        return;
      }
      if (e.key === "Escape") {
        setQuickMode("select");
        setSelectedTextBlock(null);
        setSelectedImageBlock(null);
        setPendingSig(null);
        setPendingInsertImage(null);
        setInkStrokes([]);
        setCompareReport(null);
        setOrganizeGridOpen(false);
        return;
      }
      if (typing) return;

      if (e.key === "Home") {
        setActiveIndex(0);
      } else if (e.key === "End") {
        setActiveIndex(Math.max(0, pages.length - 1));
      } else if (e.key === "PageDown") {
        setActiveIndex((i) => Math.min(pages.length - 1, i + 1));
      } else if (e.key === "PageUp") {
        setActiveIndex((i) => Math.max(0, i - 1));
      } else if (e.key.toLowerCase() === "v") {
        setQuickMode("select");
      } else if (e.key.toLowerCase() === "e") {
        setQuickMode("edit_content");
      } else if (e.key.toLowerCase() === "s") {
        setQuickMode("comment");
      } else if (e.key.toLowerCase() === "u") {
        setQuickMode("highlight");
      } else if (e.key.toLowerCase() === "d") {
        setQuickMode("draw");
      } else if (e.key.toLowerCase() === "t") {
        setQuickMode("text");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pages.length, activeIndex, onSave, onUndo, onRedo]);

  // Render active page
  const activeItem = pages[activeIndex];
  const currentSourcePage = activeItem?.sourcePage ?? 1;

  useEffect(() => {
    if (!activeItem) return;
    let cancelled = false;
    setLoadingPage(true);
    pdfApi
      .renderPage(meta.file_path, activeItem.sourcePage, zoom)
      .then((res) => {
        if (!cancelled) setRendered(res);
      })
      .catch((err) => {
        if (!cancelled) onStatus("err", `Render failed: ${err}`);
      })
      .finally(() => {
        if (!cancelled) setLoadingPage(false);
      });
    return () => {
      cancelled = true;
    };
  }, [meta.file_path, activeItem, zoom, onStatus]);

  // Parse existing editable text & image objects when Edit PDF mode is active
  useEffect(() => {
    if (quickMode !== "edit_content") return;
    let cancelled = false;
    setSelectedTextBlock(null);
    setSelectedImageBlock(null);
    pdfApi
      .inspectPageElements(meta.file_path, currentSourcePage)
      .then((res) => {
        if (!cancelled) {
          setEditableContent(res);
          if (res.text_blocks.length === 0 && res.image_blocks.length === 0) {
            onStatus(
              "idle",
              "No vector text/image objects on this page (possibly a flat scan). Use Add Text or Redact."
            );
          } else {
            onStatus(
              "ok",
              `In-Place Edit: ${res.text_blocks.length} text block(s) & ${res.image_blocks.length} image(s) detected. Click any box to edit live.`
            );
          }
        }
      })
      .catch((err) => {
        if (!cancelled) onStatus("err", `Could not inspect page content: ${err}`);
      });
    return () => {
      cancelled = true;
    };
  }, [quickMode, meta.file_path, currentSourcePage, onStatus]);

  // Lazy load thumbnails when thumbnail drawer or Organize Grid opens
  useEffect(() => {
    if (rightTab !== "thumbnails" && !organizeGridOpen) return;
    let cancelled = false;
    const cap = Math.min(meta.page_count, 40);
    (async () => {
      for (let p = 1; p <= cap; p++) {
        if (cancelled) return;
        if (thumbnails[p]) continue;
        try {
          const t = await pdfApi.renderPage(meta.file_path, p, 0.34);
          if (!cancelled) {
            setThumbnails((prev) => ({ ...prev, [p]: t.data_url }));
          }
        } catch {
          // ignore
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [rightTab, organizeGridOpen, meta.file_path, meta.page_count, thumbnails]);

  // Auto-load right drawer data when switched to bookmarks / forms / preflight / summary
  useEffect(() => {
    if (rightTab === "bookmarks" && bookmarks === null) {
      pdfApi
        .listBookmarks(meta.file_path)
        .then(setBookmarks)
        .catch((err) => onStatus("err", String(err)));
    } else if (rightTab === "forms" && formFields === null) {
      pdfApi
        .listFormFields(meta.file_path)
        .then((fields) => {
          setFormFields(fields);
          const init: Record<string, string> = {};
          for (const f of fields) init[f.name] = f.value;
          setFormDraft(init);
        })
        .catch((err) => onStatus("err", String(err)));
    } else if (rightTab === "preflight" && preflight === null) {
      pdfApi
        .preflightAudit(meta.file_path)
        .then(setPreflight)
        .catch((err) => onStatus("err", String(err)));
    } else if (rightTab === "summary" && summary === null) {
      pdfApi
        .summarizePdf(meta.file_path, 5)
        .then(setSummary)
        .catch((err) => onStatus("err", String(err)));
    }
  }, [rightTab, meta.file_path, bookmarks, formFields, preflight, summary, onStatus]);

  const activateMode = (mode: QuickMode) => {
    setQuickMode(mode);
    setSelectedTextBlock(null);
    setSelectedImageBlock(null);
    if (mode === "sign") {
      setSigModalOpen(true);
    } else if (mode === "highlight") {
      setOverlayRect({ x: 0.14, y: 0.25, width: 0.42, height: 0.045 });
    } else if (mode === "redact") {
      setOverlayRect({ x: 0.14, y: 0.3, width: 0.34, height: 0.05 });
    } else if (mode === "stamp") {
      setOverlayRect({ x: 0.56, y: 0.12, width: 0.28, height: 0.075 });
    } else if (mode === "draw") {
      setInkStrokes([]);
    }
  };

  // Draggable & Corner-Resizable Overlay Pointer Handlers
  const startOverlayDrag = (e: React.PointerEvent<HTMLDivElement>, kind: "move" | "resize") => {
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    interactionRef.current = {
      kind,
      startX: e.clientX,
      startY: e.clientY,
      orig: { ...overlayRect },
    };
  };

  const moveOverlayDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    const active = interactionRef.current;
    const stage = stageRef.current;
    if (!active || !stage) return;
    const b = stage.getBoundingClientRect();
    const dx = (e.clientX - active.startX) / b.width;
    const dy = (e.clientY - active.startY) / b.height;
    if (active.kind === "move") {
      setOverlayRect({
        ...active.orig,
        x: Math.max(0, Math.min(1 - active.orig.width, active.orig.x + dx)),
        y: Math.max(0, Math.min(1 - active.orig.height, active.orig.y + dy)),
      });
    } else {
      setOverlayRect({
        ...active.orig,
        width: Math.max(0.05, Math.min(1 - active.orig.x, active.orig.width + dx)),
        height: Math.max(0.025, Math.min(1 - active.orig.y, active.orig.height + dy)),
      });
    }
  };

  const endOverlayDrag = () => {
    interactionRef.current = null;
  };

  const getNormPoint = (clientX: number, clientY: number): NormPoint | null => {
    const stage = stageRef.current;
    if (!stage) return null;
    const b = stage.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(1, (clientX - b.left) / b.width)),
      y: Math.max(0, Math.min(1, (clientY - b.top) / b.height)),
    };
  };

  const onStagePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const pt = getNormPoint(e.clientX, e.clientY);
    if (!pt) return;
    if (quickMode === "text") {
      setTextPos(pt);
    } else if (quickMode === "comment") {
      setNotePos(pt);
    } else if (quickMode === "draw") {
      e.currentTarget.setPointerCapture(e.pointerId);
      drawingInkRef.current = true;
      setInkStrokes((prev) => [...prev, [pt]]);
    } else if (quickMode === "edit_content") {
      setSelectedTextBlock(null);
      setSelectedImageBlock(null);
    }
  };

  const onStagePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (quickMode !== "draw" || !drawingInkRef.current) return;
    const pt = getNormPoint(e.clientX, e.clientY);
    if (!pt) return;
    setInkStrokes((prev) => {
      if (prev.length === 0) return [[pt]];
      const copy = [...prev];
      copy[copy.length - 1] = [...copy[copy.length - 1], pt];
      return copy;
    });
  };

  const onStagePointerUp = () => {
    drawingInkRef.current = false;
  };

  // Helper: execute any mutation straight into a session temp file so edits feel INSTANT + Undoable!
  const applyMutation = async (
    prefix: string,
    work: (outPath: string) => Promise<void>,
    successMsg: string
  ) => {
    setBusy(true);
    try {
      const tmp = await pdfApi.createTempOutput(prefix);
      await work(tmp);
      await onPushSnapshot(tmp);
      onStatus("ok", `${successMsg} (Press Ctrl+S to save, Ctrl+Z to undo)`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  // All Tool Actions
  const handleRunSearch = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (!searchQuery.trim()) return;
    setBusy(true);
    try {
      const hits = await pdfApi.searchText(meta.file_path, searchQuery);
      setSearchHits(hits);
      setRightTab("search");
      if (hits.length > 0) {
        const idx = pages.findIndex((p) => p.sourcePage === hits[0].page_number);
        if (idx >= 0) setActiveIndex(idx);
        onStatus("ok", `Found matches on ${hits.length} page(s).`);
      } else {
        onStatus("idle", `No matches for "${searchQuery}".`);
      }
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleExtractText = async () => {
    setBusy(true);
    try {
      const text = await pdfApi.extractText(meta.file_path);
      setExtractedText(text);
      setRightTab("text");
      onStatus("ok", `Extracted ${text.length} characters.`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCompare = async () => {
    const other = await pickOpenPdf();
    if (!other) return;
    setBusy(true);
    try {
      const rep = await pdfApi.comparePdfs(meta.file_path, other, currentSourcePage);
      setCompareReport(rep);
      onStatus(
        "ok",
        `Compared page ${rep.page_number}: ${rep.diff_pixel_percent.toFixed(2)}% visual change.`
      );
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async () => {
    const stem = meta.file_name.replace(/\.pdf$/i, "");
    setBusy(true);
    try {
      if (exportFormat === "docx") {
        const out = await pickSaveWithExt(`${stem}.docx`, "Word Document", "docx");
        if (!out) return;
        const n = await pdfApi.exportDocx(meta.file_path, out);
        onStatus("ok", `Exported ${n} page(s) to editable Word (.docx) -> ${out}`);
      } else if (exportFormat === "md") {
        const out = await pickSaveWithExt(`${stem}.md`, "Markdown", "md");
        if (!out) return;
        const n = await pdfApi.exportMarkdown(meta.file_path, out);
        onStatus("ok", `Exported ${n} page(s) to Markdown -> ${out}`);
      } else if (exportFormat === "html") {
        const out = await pickSaveWithExt(`${stem}.html`, "HTML Document", "html");
        if (!out) return;
        const n = await pdfApi.exportHtml(meta.file_path, out);
        onStatus("ok", `Exported ${n} page(s) to HTML -> ${out}`);
      } else {
        const dir = await pickOutputDir();
        if (!dir) return;
        const files = await pdfApi.exportImages(meta.file_path, dir, exportFormat, 150);
        onStatus("ok", `Exported ${files.length} ${exportFormat.toUpperCase()} images to ${dir}`);
      }
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleBurst = async () => {
    const dir = await pickOutputDir();
    if (!dir) return;
    setBusy(true);
    try {
      const files = await pdfApi.burstPdf(meta.file_path, burstSize, dir);
      onStatus("ok", `Split into ${files.length} PDF files (${burstSize} page(s) each) in ${dir}`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSaveOrganizedLive = async () => {
    await applyMutation(
      "organize",
      async (out) => {
        await pdfApi.saveOrganized(
          meta.file_path,
          pages.map((p) => ({ source_page: p.sourcePage, rotate_delta: p.rotateDelta })),
          out
        );
      },
      `Applied page organization (${pages.length} pages)`
    );
    setOrganizeGridOpen(false);
  };

  const handleInsertBlankPage = async (afterPage1Based: number) => {
    await applyMutation(
      "blank",
      async (out) => {
        await pdfApi.insertBlankPage(meta.file_path, afterPage1Based, out);
      },
      `Inserted blank A4 page after page ${afterPage1Based}`
    );
  };

  const handleExtractSelected = async (pageNumbers: number[]) => {
    if (pageNumbers.length === 0) return;
    const out = await pickSavePdf(`extracted-${meta.file_name}`);
    if (!out) return;
    setBusy(true);
    try {
      const count = await pdfApi.split(meta.file_path, pageNumbers.join(","), out);
      onStatus("ok", `Extracted ${count} page(s) -> ${out}`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleMerge = async () => {
    const picked = await pickMultiplePdfs();
    if (picked.length === 0) return;
    await applyMutation(
      "merge",
      async (out) => {
        await pdfApi.merge([meta.file_path, ...picked], out);
      },
      `Combined ${picked.length + 1} PDFs`
    );
  };

  const handleSplit = async () => {
    const out = await pickSavePdf(`split-${meta.file_name}`);
    if (!out) return;
    setBusy(true);
    try {
      const count = await pdfApi.split(meta.file_path, splitSpec, out);
      onStatus("ok", `Extracted ${count} pages -> ${out}`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCompress = async () => {
    const out = await pickSavePdf(`compressed-${meta.file_name}`);
    if (!out) return;
    setBusy(true);
    try {
      const r = await pdfApi.compress(meta.file_path, compressPreset, out);
      onStatus(
        "ok",
        `Compressed ${formatBytes(r.original_bytes)} → ${formatBytes(r.compressed_bytes)} (${r.reduction_percent.toFixed(1)}% saved, ${r.images_recompressed} images)`
      );
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleStartInsertImage = async () => {
    const imgPath = await pickSingleImage();
    if (!imgPath) return;
    setPendingInsertImage(imgPath);
    setOverlayRect({ x: 0.25, y: 0.25, width: 0.35, height: 0.25 });
    setQuickMode("insert_image");
  };

  const handleImagesToPdf = async () => {
    const imgs = await pickImages();
    if (imgs.length === 0) return;
    const out = await pickSavePdf("images-combined.pdf");
    if (!out) return;
    setBusy(true);
    try {
      const count = await pdfApi.imagesToPdf(imgs, out);
      onStatus("ok", `Created ${count}-page PDF -> ${out}`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSaveForms = async () => {
    await applyMutation(
      "forms",
      async (out) => {
        await pdfApi.fillFormFields(meta.file_path, formDraft, out);
      },
      "Filled PDF form fields"
    );
  };

  const handleSaveTextBlockInPlace = async (deleteBlock = false) => {
    if (!selectedTextBlock) return;
    const block = selectedTextBlock;
    setSelectedTextBlock(null);
    await applyMutation(
      "edit-text",
      async (out) => {
        await pdfApi.editTextBlock(
          meta.file_path,
          currentSourcePage,
          block.op_index,
          deleteBlock ? "" : editBlockValue,
          deleteBlock ? null : editBlockFontSize,
          null,
          null,
          deleteBlock ? null : editBlockColor.rgb,
          editBlockBold,
          out
        );
      },
      deleteBlock ? "Deleted text from PDF" : "Edited text directly inside PDF"
    );
  };

  const handleFindReplaceInPlace = async () => {
    if (!findTextVal.trim()) return;
    let count = 0;
    await applyMutation(
      "fnr",
      async (out) => {
        count = await pdfApi.findReplaceText(
          meta.file_path,
          findTextVal,
          replaceTextVal,
          null,
          out
        );
      },
      `Replaced ${count} occurrence(s) in place`
    );
  };

  const handleReplaceImageInPlace = async () => {
    if (!selectedImageBlock) return;
    const imgPath = await pickSingleImage();
    if (!imgPath) return;
    const target = selectedImageBlock;
    setSelectedImageBlock(null);
    await applyMutation(
      "replace-img",
      async (out) => {
        await pdfApi.replacePdfImage(
          meta.file_path,
          currentSourcePage,
          target.xobject_name,
          imgPath,
          out
        );
      },
      `Replaced embedded image (${target.xobject_name})`
    );
  };

  const handleDeleteImageInPlace = async () => {
    if (!selectedImageBlock) return;
    const target = selectedImageBlock;
    setSelectedImageBlock(null);
    await applyMutation(
      "delete-img",
      async (out) => {
        await pdfApi.deletePdfImage(meta.file_path, currentSourcePage, target.op_index, out);
      },
      `Deleted embedded image (${target.xobject_name})`
    );
  };

  const handleApplyInteractive = async () => {
    const mode = quickMode;
    await applyMutation(
      mode,
      async (out) => {
        if (mode === "sign" && pendingSig) {
          await pdfApi.stampSignature(meta.file_path, currentSourcePage, pendingSig, overlayRect, out);
        } else if (mode === "insert_image" && pendingInsertImage) {
          await pdfApi.insertImageOnPage(
            meta.file_path,
            currentSourcePage,
            pendingInsertImage,
            overlayRect,
            out
          );
        } else if (mode === "text") {
          await pdfApi.addText(
            meta.file_path,
            currentSourcePage,
            textDraft,
            textPos.x,
            textPos.y,
            textSize,
            editBlockColor.rgb,
            out
          );
        } else if (mode === "comment") {
          await pdfApi.addStickyNote(
            meta.file_path,
            currentSourcePage,
            "Paperbat User",
            noteComment,
            notePos.x,
            notePos.y,
            out
          );
        } else if (mode === "draw") {
          await pdfApi.addFreehandInk(
            meta.file_path,
            currentSourcePage,
            inkStrokes,
            2.6,
            inkColor.rgb,
            out
          );
        } else if (mode === "highlight") {
          await pdfApi.addHighlight(
            meta.file_path,
            currentSourcePage,
            overlayRect,
            { r: 1.0, g: 0.88, b: 0.15 },
            out
          );
        } else if (mode === "redact") {
          await pdfApi.addRedact(meta.file_path, currentSourcePage, overlayRect, out);
        } else if (mode === "stamp") {
          const preset = STAMP_PRESETS[stampIndex];
          await pdfApi.addStamp(
            meta.file_path,
            currentSourcePage,
            preset.label,
            overlayRect,
            preset.color,
            out
          );
        }
      },
      `Applied ${mode}`
    );
    setPendingSig(null);
    setPendingInsertImage(null);
    setInkStrokes([]);
    setQuickMode("select");
  };

  const movePage = (idx: number, dir: -1 | 1) => {
    const target = idx + dir;
    if (target < 0 || target >= pages.length) return;
    const next = [...pages];
    [next[idx], next[target]] = [next[target], next[idx]];
    setPages(next);
    setActiveIndex(target);
    setDirtyOrder(true);
  };

  const rotatePage = (idx: number) => {
    setPages((prev) =>
      prev.map((p, i) =>
        i === idx ? { ...p, rotateDelta: (p.rotateDelta + 90) % 360 } : p
      )
    );
    setDirtyOrder(true);
  };

  const deletePage = (idx: number) => {
    if (pages.length <= 1) return;
    setPages((prev) => prev.filter((_, i) => i !== idx));
    setActiveIndex((c) => Math.max(0, Math.min(c, pages.length - 2)));
    setDirtyOrder(true);
  };

  const currentStamp = STAMP_PRESETS[stampIndex];

  return (
    <>
      {/* Secondary Sub-Nav Bar (Acrobat Document Studio top bar + Undo/Redo/Save!) */}
      <div className="studio-subbar">
        <div className="subbar-tabs">
          <button
            type="button"
            className={`subbar-tab ${leftOpen && !activeTool ? "active" : ""}`}
            onClick={() => {
              setLeftOpen(true);
              setActiveTool(null);
            }}
          >
            All tools
          </button>
          <button
            type="button"
            className={`subbar-tab ${quickMode === "edit_content" || quickMode === "text" || activeTool === "edit" ? "active" : ""}`}
            onClick={() => {
              setLeftOpen(true);
              setActiveTool("edit");
              activateMode("edit_content");
            }}
          >
            Edit
          </button>
          <button
            type="button"
            className={`subbar-tab ${activeTool === "export" ? "active" : ""}`}
            onClick={() => {
              setLeftOpen(true);
              setActiveTool("export");
            }}
          >
            Convert
          </button>
          <button
            type="button"
            className={`subbar-tab ${quickMode === "sign" || activeTool === "sign" ? "active" : ""}`}
            onClick={() => {
              setLeftOpen(true);
              setActiveTool("sign");
              activateMode("sign");
            }}
          >
            E-Sign
          </button>
          <button
            type="button"
            className={`subbar-tab ${organizeGridOpen ? "active" : ""}`}
            onClick={() => setOrganizeGridOpen(true)}
          >
            Organize
          </button>
        </div>

        <div className="subbar-right">
          <form className="find-inline" onSubmit={handleRunSearch}>
            <Search size={13} color="var(--text-muted)" />
            <input
              ref={searchInputRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Find text (Ctrl+F)"
            />
          </form>

          <button
            type="button"
            className="rail-btn"
            disabled={!canUndo || busy}
            title="Undo (Ctrl+Z)"
            onClick={() => void onUndo()}
          >
            <Undo2 size={15} />
          </button>
          <button
            type="button"
            className="rail-btn"
            disabled={!canRedo || busy}
            title="Redo (Ctrl+Y)"
            onClick={() => void onRedo()}
          >
            <Redo2 size={15} />
          </button>

          {dirtyOrder && (
            <button type="button" className="btn btn-primary" disabled={busy} onClick={handleSaveOrganizedLive}>
              <Check size={13} /> Apply Page Order
            </button>
          )}

          <button
            type="button"
            className={`btn ${dirty ? "btn-primary" : ""}`}
            disabled={busy}
            onClick={() => void onSave(false)}
            title="Save to file (Ctrl+S)"
          >
            <Save size={13} /> {dirty ? "Save*" : "Save"}
          </button>
          <button
            type="button"
            className="rail-btn"
            disabled={busy}
            onClick={() => void onSave(true)}
            title="Save As… (Ctrl+Shift+S)"
          >
            <Download size={15} />
          </button>
          <button
            type="button"
            className="rail-btn"
            title="Print"
            onClick={() => window.print()}
          >
            <Printer size={15} />
          </button>
          <button
            type="button"
            className="summary-pill-btn"
            disabled={busy}
            onClick={() => setRightTab("summary")}
          >
            <Sparkles size={13} /> Quick Summary
          </button>
        </div>
      </div>

      {/* Main 4-Zone Document Studio */}
      <div className="studio-body">
        {leftOpen && (
          <aside className="all-tools-drawer">
            <div className="drawer-header">
              <span>All tools</span>
              <button type="button" className="mini-btn" onClick={() => setLeftOpen(false)}>
                <X size={15} />
              </button>
            </div>

            <div className="drawer-scroll">
              <button type="button" className="tool-row" onClick={() => setRightTab("summary")}>
                <Sparkles size={16} color="#c084fc" /> Quick Summary (Offline)
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "export" ? "active" : ""}`}
                onClick={() => setActiveTool("export")}
              >
                <FileOutput size={16} color="#f43f5e" /> Export (Word / MD / PNG)
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "edit" || quickMode === "edit_content" ? "active" : ""}`}
                onClick={() => {
                  setActiveTool("edit");
                  activateMode("edit_content");
                }}
              >
                <FileEdit size={16} color="#38bdf8" /> Edit PDF (Text &amp; Images)
              </button>
              <button type="button" className="tool-row" onClick={handleStartInsertImage}>
                <ImagePlus size={16} color="#34d399" /> Insert Image onto Page
              </button>
              <button type="button" className="tool-row" onClick={handleImagesToPdf}>
                <FilePlus2 size={16} color="#fb7185" /> Create PDF from Images
              </button>
              <button type="button" className="tool-row" onClick={handleMerge}>
                <Combine size={16} color="#f97316" /> Combine files (Merge)
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "organize" ? "active" : ""}`}
                onClick={() => {
                  setActiveTool("organize");
                  setOrganizeGridOpen(true);
                }}
              >
                <Grid2x2 size={16} color="#60a5fa" /> Organize Pages Grid
              </button>
              <button
                type="button"
                className="tool-row"
                onClick={() => void handleInsertBlankPage(currentSourcePage)}
              >
                <FilePlus size={16} color="#38bdf8" /> Insert Blank Page
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "burst" ? "active" : ""}`}
                onClick={() => setActiveTool("burst")}
              >
                <SplitSquareVertical size={16} color="#fb923c" /> Split / Burst Chunks
              </button>
              <button
                type="button"
                className={`tool-row ${quickMode === "comment" ? "active" : ""}`}
                onClick={() => activateMode("comment")}
              >
                <MessageSquarePlus size={16} color="#facc15" /> Add Comment (Sticky Note)
              </button>
              <button
                type="button"
                className={`tool-row ${quickMode === "draw" ? "active" : ""}`}
                onClick={() => activateMode("draw")}
              >
                <Pencil size={16} color="#fb7185" /> Freehand Draw (Ink)
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "sign" ? "active" : ""}`}
                onClick={() => {
                  setActiveTool("sign");
                  activateMode("sign");
                }}
              >
                <PenTool size={16} color="#a78bfa" /> Fill &amp; Sign
              </button>
              <button
                type="button"
                className={`tool-row ${rightTab === "forms" ? "active" : ""}`}
                onClick={() => setRightTab("forms")}
              >
                <ClipboardList size={16} color="#22d3ee" /> Fill PDF Forms
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "compress" ? "active" : ""}`}
                onClick={() => setActiveTool("compress")}
              >
                <Minimize2 size={16} color="#fb923c" /> Compress a PDF
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "crop" ? "active" : ""}`}
                onClick={() => setActiveTool("crop")}
              >
                <Crop size={16} color="#34d399" /> Crop pages
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "bates" ? "active" : ""}`}
                onClick={() => setActiveTool("bates")}
              >
                <Hash size={16} color="#818cf8" /> Headers, Footers &amp; Bates
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "stamp" ? "active" : ""}`}
                onClick={() => {
                  setActiveTool("stamp");
                  activateMode("stamp");
                }}
              >
                <Stamp size={16} color="#4ade80" /> Add a Stamp
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "watermark" ? "active" : ""}`}
                onClick={() => setActiveTool("watermark")}
              >
                <Droplets size={16} color="#2dd4bf" /> Add Watermark
              </button>
              <button type="button" className="tool-row" onClick={handleCompare}>
                <GitCompare size={16} color="#f472b6" /> Compare files (Visual Diff)
              </button>
              <button
                type="button"
                className={`tool-row ${rightTab === "preflight" ? "active" : ""}`}
                onClick={() => setRightTab("preflight")}
              >
                <ShieldCheck size={16} color="#4ade80" /> Preflight Print Audit
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "protect" ? "active" : ""}`}
                onClick={() => setActiveTool("protect")}
              >
                <Lock size={16} color="#facc15" /> Protect a PDF (AES-256)
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "unlock" ? "active" : ""}`}
                onClick={() => setActiveTool("unlock")}
              >
                <Unlock size={16} color="#94a3b8" /> Unlock a PDF
              </button>
              <button
                type="button"
                className={`tool-row ${activeTool === "redact" ? "active" : ""}`}
                onClick={() => {
                  setActiveTool("redact");
                  activateMode("redact");
                }}
              >
                <EyeOff size={16} color="#ef4444" /> Redact a PDF
              </button>
              <button
                type="button"
                className="tool-row"
                onClick={() =>
                  void applyMutation(
                    "sanitize",
                    async (out) => {
                      await pdfApi.sanitizeMetadata(meta.file_path, out);
                    },
                    "Sanitized hidden metadata"
                  )
                }
              >
                <ShieldOff size={16} color="#f87171" /> Sanitize Hidden Metadata
              </button>
              <button type="button" className="tool-row" onClick={handleExtractText}>
                <FileText size={16} color="#c084fc" /> Extract All Text
              </button>
            </div>

            {/* Contextual inline tool panels */}
            {activeTool === "edit" && (
              <div className="tool-config-box">
                <div style={{ fontSize: 12, color: "var(--blue)", fontWeight: 600 }}>
                  In-Place PDF Editor
                </div>
                <p style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.4 }}>
                  Click any blue text box or violet image box on the page to edit or delete directly.
                </p>
                <button type="button" className="btn btn-square" onClick={() => activateMode("text")}>
                  <Type size={13} /> Add New Text Box
                </button>
                <div style={{ borderTop: "1px solid var(--border)", paddingTop: 8 }}>
                  <label>Find &amp; Replace Across PDF</label>
                  <input
                    className="input"
                    value={findTextVal}
                    onChange={(e) => setFindTextVal(e.target.value)}
                    placeholder="Find existing text…"
                    style={{ marginBottom: 6 }}
                  />
                  <input
                    className="input"
                    value={replaceTextVal}
                    onChange={(e) => setReplaceTextVal(e.target.value)}
                    placeholder="Replace with…"
                  />
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy || !findTextVal.trim()}
                  onClick={handleFindReplaceInPlace}
                >
                  Replace All Live
                </button>
              </div>
            )}

            {activeTool === "export" && (
              <div className="tool-config-box">
                <div>
                  <label>Export Format</label>
                  <select
                    className="select"
                    value={exportFormat}
                    onChange={(e) =>
                      setExportFormat(e.target.value as "docx" | "md" | "html" | "png" | "jpeg")
                    }
                  >
                    <option value="docx">Microsoft Word (.docx) — Offline</option>
                    <option value="md">Markdown (.md)</option>
                    <option value="html">Standalone Web Page (.html)</option>
                    <option value="png">PNG Images (150 DPI)</option>
                    <option value="jpeg">JPEG Images (150 DPI)</option>
                  </select>
                </div>
                <button type="button" className="btn btn-primary" disabled={busy} onClick={handleExport}>
                  Export Now…
                </button>
              </div>
            )}

            {activeTool === "compress" && (
              <div className="tool-config-box">
                <div>
                  <label>Compression Level</label>
                  <select
                    className="select"
                    value={compressPreset}
                    onChange={(e) => setCompressPreset(e.target.value as CompressPreset)}
                  >
                    <option value="light">Light (85% JPEG, 2400px)</option>
                    <option value="balanced">Balanced (68% JPEG, 1600px)</option>
                    <option value="extreme">Extreme (45% JPEG, 1100px)</option>
                  </select>
                </div>
                <button type="button" className="btn btn-primary" disabled={busy} onClick={handleCompress}>
                  Compress &amp; Save…
                </button>
              </div>
            )}

            {(activeTool === "organize" || activeTool === "burst") && (
              <div className="tool-config-box">
                <div>
                  <label>Extract Page Ranges</label>
                  <input
                    className="input"
                    value={splitSpec}
                    onChange={(e) => setSplitSpec(e.target.value)}
                    placeholder="1-3, 5"
                  />
                </div>
                <button type="button" className="btn btn-primary" disabled={busy} onClick={handleSplit}>
                  <Scissors size={13} /> Extract Range…
                </button>
                <div style={{ borderTop: "1px solid var(--border)", paddingTop: 8 }}>
                  <label>Burst Into Chunks (Pages per file)</label>
                  <input
                    type="number"
                    className="input"
                    min={1}
                    max={meta.page_count}
                    value={burstSize}
                    onChange={(e) => setBurstSize(Math.max(1, Number(e.target.value)))}
                  />
                </div>
                <button type="button" className="btn" disabled={busy} onClick={handleBurst}>
                  Burst to Folder…
                </button>
              </div>
            )}

            {activeTool === "crop" && (
              <div className="tool-config-box">
                <div>
                  <label>Trim All Margins ({cropMarginPct}%)</label>
                  <input
                    type="range"
                    min={1}
                    max={25}
                    value={cropMarginPct}
                    onChange={(e) => setCropMarginPct(Number(e.target.value))}
                    style={{ width: "100%" }}
                  />
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy}
                  onClick={() => {
                    const frac = cropMarginPct / 100;
                    void applyMutation(
                      "crop",
                      async (out) => {
                        await pdfApi.cropPages(
                          meta.file_path,
                          { top: frac, bottom: frac, left: frac, right: frac },
                          out
                        );
                      },
                      `Cropped margins by ${cropMarginPct}%`
                    );
                  }}
                >
                  Apply Crop Live
                </button>
              </div>
            )}

            {activeTool === "bates" && (
              <div className="tool-config-box">
                <div>
                  <label>Header Text</label>
                  <input
                    className="input"
                    value={headerText}
                    onChange={(e) => setHeaderText(e.target.value)}
                    placeholder="Company / Case Title"
                  />
                </div>
                <div>
                  <label>Footer Text</label>
                  <input
                    className="input"
                    value={footerText}
                    onChange={(e) => setFooterText(e.target.value)}
                    placeholder="Confidential"
                  />
                </div>
                <div>
                  <label>Bates Prefix</label>
                  <input
                    className="input"
                    value={batesPrefix}
                    onChange={(e) => setBatesPrefix(e.target.value)}
                    placeholder="EXH-"
                  />
                </div>
                <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                  <input
                    type="checkbox"
                    checked={includePageNums}
                    onChange={(e) => setIncludePageNums(e.target.checked)}
                  />
                  Include &quot;Page N of M&quot;
                </label>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy}
                  onClick={() =>
                    void applyMutation(
                      "bates",
                      async (out) => {
                        await pdfApi.addHeaderFooterBates(
                          meta.file_path,
                          {
                            header_text: headerText.trim() || null,
                            footer_text: footerText.trim() || null,
                            include_page_numbers: includePageNums,
                            bates_prefix: batesPrefix.trim() || null,
                            bates_start: 1,
                            font_size: 9.5,
                          },
                          out
                        );
                      },
                      "Applied headers, footers & Bates numbering"
                    )
                  }
                >
                  Apply Live
                </button>
              </div>
            )}

            {activeTool === "watermark" && (
              <div className="tool-config-box">
                <div>
                  <label>Watermark Text</label>
                  <input
                    className="input"
                    value={watermarkText}
                    onChange={(e) => setWatermarkText(e.target.value)}
                  />
                </div>
                <div>
                  <label>Opacity ({Math.round(watermarkOpacity * 100)}%)</label>
                  <input
                    type="range"
                    min={0.08}
                    max={0.6}
                    step={0.04}
                    value={watermarkOpacity}
                    onChange={(e) => setWatermarkOpacity(Number(e.target.value))}
                    style={{ width: "100%" }}
                  />
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy}
                  onClick={() =>
                    void applyMutation(
                      "watermark",
                      async (out) => {
                        await pdfApi.addWatermark(
                          meta.file_path,
                          watermarkText,
                          watermarkOpacity,
                          56,
                          out
                        );
                      },
                      "Added watermark to all pages"
                    )
                  }
                >
                  Apply Watermark Live
                </button>
              </div>
            )}

            {(activeTool === "protect" || activeTool === "unlock") && (
              <div className="tool-config-box">
                <div>
                  <label>
                    {activeTool === "protect" ? "New AES-256 Password" : "Current PDF Password"}
                  </label>
                  <input
                    type="password"
                    className="input"
                    value={passwordInput}
                    onChange={(e) => setPasswordInput(e.target.value)}
                    placeholder="Enter password…"
                  />
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy || !passwordInput}
                  onClick={async () => {
                    const pw = passwordInput;
                    const out = await pickSavePdf(
                      `${activeTool === "protect" ? "protected" : "unlocked"}-${meta.file_name}`
                    );
                    if (!out) return;
                    setBusy(true);
                    try {
                      if (activeTool === "protect") {
                        await pdfApi.protect(meta.file_path, pw, out);
                        onStatus("ok", `Encrypted with PDF 2.0 AES-256 -> ${out}`);
                      } else {
                        await pdfApi.unlock(meta.file_path, pw, out);
                        onStatus("ok", `Removed password -> ${out}`);
                        await onPushSnapshot(out);
                      }
                      setPasswordInput("");
                    } catch (err) {
                      onStatus("err", String(err));
                    } finally {
                      setBusy(false);
                    }
                  }}
                >
                  {activeTool === "protect" ? "Encrypt & Save…" : "Unlock & Save…"}
                </button>
              </div>
            )}
          </aside>
        )}

        {/* Center Document Canvas */}
        <section className="canvas-area">
          {/* Floating Vertical Quick-Action Bar */}
          <div className="floating-quick-bar">
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "select" ? "active" : ""}`}
              title="Select / View (Esc)"
              onClick={() => setQuickMode("select")}
            >
              <MousePointer2 size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "edit_content" ? "active" : ""}`}
              title="Edit Existing Text & Images (E)"
              onClick={() => activateMode("edit_content")}
            >
              <FileEdit size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "comment" ? "active" : ""}`}
              title="Sticky Note Comment (S)"
              onClick={() => activateMode("comment")}
            >
              <MessageSquarePlus size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "highlight" ? "active" : ""}`}
              title="Highlight Region (U)"
              onClick={() => activateMode("highlight")}
            >
              <Highlighter size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "draw" ? "active" : ""}`}
              title="Freehand Ink Draw (D)"
              onClick={() => activateMode("draw")}
            >
              <Pencil size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "text" ? "active" : ""}`}
              title="Add New Text (T)"
              onClick={() => activateMode("text")}
            >
              <Type size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "sign" ? "active" : ""}`}
              title="Fill & Sign"
              onClick={() => activateMode("sign")}
            >
              <PenTool size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "stamp" ? "active" : ""}`}
              title="Add Stamp"
              onClick={() => activateMode("stamp")}
            >
              <Stamp size={16} />
            </button>
            <button
              type="button"
              className={`quick-tool-btn ${quickMode === "redact" ? "active" : ""}`}
              title="Permanent Black Redact"
              onClick={() => activateMode("redact")}
            >
              <EyeOff size={16} />
            </button>
          </div>

          {/* Interactive Tool Action Banner */}
          {quickMode !== "select" && (
            <div className="active-mode-banner">
              {quickMode === "edit_content" && (
                <>
                  {selectedImageBlock ? (
                    <>
                      <span style={{ color: "#c084fc", fontWeight: 600 }}>
                        Selected Image ({selectedImageBlock.xobject_name}):
                      </span>
                      <button type="button" className="btn btn-primary" disabled={busy} onClick={handleReplaceImageInPlace}>
                        Replace Image…
                      </button>
                      <button type="button" className="btn btn-danger" disabled={busy} onClick={handleDeleteImageInPlace}>
                        <Trash2 size={13} /> Delete Image
                      </button>
                    </>
                  ) : (
                    <span>
                      <strong>In-Place Edit Mode:</strong> Click any blue text box or violet image box on the page to edit live (edits are instant &amp; undoable with <kbd>Ctrl+Z</kbd>).
                    </span>
                  )}
                </>
              )}
              {quickMode === "text" && (
                <>
                  <span>Click page to place text:</span>
                  <input
                    className="input"
                    style={{ width: 200 }}
                    value={textDraft}
                    onChange={(e) => setTextDraft(e.target.value)}
                  />
                  <input
                    type="number"
                    className="input"
                    style={{ width: 64 }}
                    min={8}
                    max={72}
                    value={textSize}
                    onChange={(e) => setTextSize(Number(e.target.value))}
                  />
                </>
              )}
              {quickMode === "comment" && (
                <>
                  <span>Click page to drop sticky note:</span>
                  <input
                    className="input"
                    style={{ width: 240 }}
                    value={noteComment}
                    onChange={(e) => setNoteComment(e.target.value)}
                  />
                </>
              )}
              {quickMode === "draw" && (
                <>
                  <span>Draw directly on page ({inkStrokes.length} strokes):</span>
                  {TEXT_COLORS.map((c) => (
                    <button
                      key={c.css}
                      type="button"
                      onClick={() => setInkColor(c)}
                      style={{
                        width: 20,
                        height: 20,
                        borderRadius: "50%",
                        background: c.css,
                        border: inkColor.css === c.css ? "2px solid var(--blue)" : "2px solid transparent",
                        cursor: "pointer",
                      }}
                    />
                  ))}
                  <button type="button" className="btn" onClick={() => setInkStrokes([])}>
                    Clear Ink
                  </button>
                </>
              )}
              {quickMode === "highlight" && (
                <span>Drag or resize the yellow highlight box, then click Apply.</span>
              )}
              {quickMode === "redact" && (
                <span style={{ color: "var(--danger)" }}>
                  Drag or resize the black redaction box over sensitive info, then click Apply.
                </span>
              )}
              {quickMode === "insert_image" && (
                <span>Drag or resize the image box, then click Apply to embed into the PDF.</span>
              )}
              {quickMode === "stamp" && (
                <>
                  <span>Stamp:</span>
                  <select
                    className="select"
                    style={{ width: 150 }}
                    value={stampIndex}
                    onChange={(e) => setStampIndex(Number(e.target.value))}
                  >
                    {STAMP_PRESETS.map((s, i) => (
                      <option key={s.label} value={i}>
                        {s.label}
                      </option>
                    ))}
                  </select>
                </>
              )}
              {quickMode === "sign" && (
                <span>
                  {pendingSig
                    ? "Drag or resize your signature, then click Apply."
                    : "Draw or type your signature first."}
                </span>
              )}

              {quickMode !== "edit_content" &&
                (quickMode !== "sign" || pendingSig) &&
                (quickMode !== "draw" || inkStrokes.length > 0) && (
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={busy}
                    onClick={handleApplyInteractive}
                  >
                    <Check size={13} /> Apply Live
                  </button>
                )}
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setQuickMode("select");
                  setSelectedTextBlock(null);
                  setSelectedImageBlock(null);
                  setPendingSig(null);
                  setPendingInsertImage(null);
                  setInkStrokes([]);
                }}
              >
                Done
              </button>
            </div>
          )}

          <div className="viewer-scroll">
            {loadingPage && !rendered ? (
              <div style={{ color: "var(--text-muted)", marginTop: 100 }}>
                Rendering page via pure-Rust hayro…
              </div>
            ) : rendered ? (
              <div
                ref={stageRef}
                className="page-stage"
                onPointerDown={onStagePointerDown}
                onPointerMove={onStagePointerMove}
                onPointerUp={onStagePointerUp}
                style={{
                  cursor:
                    quickMode === "text" || quickMode === "comment" || quickMode === "draw"
                      ? "crosshair"
                      : "default",
                }}
              >
                <img
                  className="page-img"
                  src={rendered.data_url}
                  alt={`Page ${rendered.page_number}`}
                  style={{
                    transform: activeItem?.rotateDelta
                      ? `rotate(${activeItem.rotateDelta}deg)`
                      : undefined,
                    filter: invertPageDark ? "invert(0.92) hue-rotate(180deg)" : undefined,
                  }}
                />

                {/* Acrobat-Style Clickable Bounding Boxes + Floating Inline Text Popover */}
                {quickMode === "edit_content" && editableContent && (
                  <>
                    {editableContent.image_blocks.map((img) => {
                      const isSel = selectedImageBlock?.op_index === img.op_index;
                      return (
                        <div
                          key={`img-${img.op_index}`}
                          className={`edit-bbox edit-bbox-image ${isSel ? "selected" : ""}`}
                          style={{
                            left: `${img.x * 100}%`,
                            top: `${img.y * 100}%`,
                            width: `${img.width * 100}%`,
                            height: `${img.height * 100}%`,
                          }}
                          title={`Click to replace or delete image (${img.xobject_name})`}
                          onClick={(e) => {
                            e.stopPropagation();
                            setSelectedTextBlock(null);
                            setSelectedImageBlock(img);
                          }}
                        />
                      );
                    })}
                    {editableContent.text_blocks.map((tb) => {
                      const isSel = selectedTextBlock?.op_index === tb.op_index;
                      return (
                        <div
                          key={`txt-${tb.op_index}`}
                          className={`edit-bbox edit-bbox-text ${isSel ? "selected" : ""}`}
                          style={{
                            left: `${tb.x * 100}%`,
                            top: `${tb.y * 100}%`,
                            width: `${tb.width * 100}%`,
                            height: `${tb.height * 100}%`,
                          }}
                          title={`Click to edit in-place: "${tb.text}"`}
                          onClick={(e) => {
                            e.stopPropagation();
                            setSelectedImageBlock(null);
                            setSelectedTextBlock(tb);
                            setEditBlockValue(tb.text);
                            setEditBlockFontSize(tb.font_size);
                            setEditBlockBold(tb.font_name.toLowerCase().includes("bold"));
                          }}
                        />
                      );
                    })}

                    {/* Floating Inline Text Editor Popover directly over the PDF page */}
                    {selectedTextBlock && (
                      <div
                        className="inline-edit-popover"
                        style={{
                          left: `${Math.min(55, Math.max(2, selectedTextBlock.x * 100))}%`,
                          top: `${Math.min(72, Math.max(2, (selectedTextBlock.y + selectedTextBlock.height) * 100 + 1.5))}%`,
                        }}
                        onClick={(e) => e.stopPropagation()}
                        onPointerDown={(e) => e.stopPropagation()}
                      >
                        <div className="inline-edit-popover-header">
                          <span>Edit PDF Text In-Place</span>
                          <button
                            type="button"
                            className="mini-btn"
                            onClick={() => setSelectedTextBlock(null)}
                          >
                            <X size={13} />
                          </button>
                        </div>
                        <div className="inline-edit-popover-body">
                          <textarea
                            className="inline-edit-textarea"
                            rows={2}
                            value={editBlockValue}
                            onChange={(e) => setEditBlockValue(e.target.value)}
                            autoFocus
                          />
                          <div className="inline-edit-controls">
                            <input
                              type="number"
                              className="input"
                              style={{ width: 62 }}
                              min={6}
                              max={96}
                              value={Math.round(editBlockFontSize)}
                              onChange={(e) => setEditBlockFontSize(Number(e.target.value))}
                              title="Font size (pt)"
                            />
                            <button
                              type="button"
                              className={`btn btn-square ${editBlockBold ? "btn-primary" : ""}`}
                              style={{ padding: "5px 9px", fontWeight: 800 }}
                              onClick={() => setEditBlockBold((b) => !b)}
                              title="Toggle Bold"
                            >
                              B
                            </button>
                            <div style={{ display: "flex", gap: 4, alignItems: "center" }}>
                              {TEXT_COLORS.map((c) => (
                                <button
                                  key={c.css}
                                  type="button"
                                  onClick={() => setEditBlockColor(c)}
                                  style={{
                                    width: 18,
                                    height: 18,
                                    borderRadius: "50%",
                                    background: c.css,
                                    border:
                                      editBlockColor.css === c.css
                                        ? "2px solid var(--blue)"
                                        : "2px solid transparent",
                                    cursor: "pointer",
                                  }}
                                />
                              ))}
                            </div>
                          </div>
                        </div>
                        <div className="inline-edit-popover-footer">
                          <button
                            type="button"
                            className="btn btn-danger"
                            disabled={busy}
                            onClick={() => void handleSaveTextBlockInPlace(true)}
                          >
                            <Trash2 size={12} /> Delete
                          </button>
                          <button
                            type="button"
                            className="btn btn-primary"
                            disabled={busy}
                            onClick={() => void handleSaveTextBlockInPlace(false)}
                          >
                            <Check size={12} /> Apply Live
                          </button>
                        </div>
                      </div>
                    )}
                  </>
                )}

                {/* Freehand vector ink live preview */}
                {quickMode === "draw" && inkStrokes.length > 0 && (
                  <svg
                    viewBox="0 0 100 100"
                    preserveAspectRatio="none"
                    style={{
                      position: "absolute",
                      inset: 0,
                      width: "100%",
                      height: "100%",
                      pointerEvents: "none",
                    }}
                  >
                    {inkStrokes.map((stroke, idx) => (
                      <polyline
                        key={idx}
                        fill="none"
                        stroke={inkColor.css}
                        strokeWidth={0.55}
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        points={stroke.map((p) => `${p.x * 100},${p.y * 100}`).join(" ")}
                      />
                    ))}
                  </svg>
                )}

                {quickMode === "text" && (
                  <div
                    style={{
                      position: "absolute",
                      left: `${textPos.x * 100}%`,
                      top: `${textPos.y * 100}%`,
                      color: editBlockColor.css,
                      fontSize: `${textSize * zoom}px`,
                      fontWeight: 500,
                      border: "1px dashed var(--blue)",
                      padding: "2px 5px",
                      background: "rgba(255,255,255,0.78)",
                      pointerEvents: "none",
                      lineHeight: 1.2,
                    }}
                  >
                    {textDraft}
                  </div>
                )}

                {quickMode === "comment" && (
                  <div
                    style={{
                      position: "absolute",
                      left: `${notePos.x * 100}%`,
                      top: `${notePos.y * 100}%`,
                      width: 24,
                      height: 24,
                      borderRadius: 4,
                      background: "#facc15",
                      border: "2px solid #a16207",
                      color: "#422006",
                      display: "grid",
                      placeItems: "center",
                      fontWeight: 900,
                      pointerEvents: "none",
                    }}
                  >
                    !
                  </div>
                )}

                {/* Draggable + Corner-Resizable Overlays */}
                {(quickMode === "sign" && pendingSig) ||
                quickMode === "highlight" ||
                quickMode === "redact" ||
                quickMode === "stamp" ||
                (quickMode === "insert_image" && pendingInsertImage) ? (
                  <div
                    className={`overlay-box selected ${
                      quickMode === "sign" || quickMode === "insert_image"
                        ? "overlay-sig"
                        : quickMode === "highlight"
                        ? "overlay-highlight"
                        : quickMode === "redact"
                        ? "overlay-redact"
                        : "overlay-stamp"
                    }`}
                    style={{
                      left: `${overlayRect.x * 100}%`,
                      top: `${overlayRect.y * 100}%`,
                      width: `${overlayRect.width * 100}%`,
                      height: `${overlayRect.height * 100}%`,
                      ...(quickMode === "stamp"
                        ? { color: currentStamp.css, borderColor: currentStamp.css }
                        : {}),
                    }}
                    onPointerDown={(e) => startOverlayDrag(e, "move")}
                    onPointerMove={moveOverlayDrag}
                    onPointerUp={endOverlayDrag}
                  >
                    {quickMode === "sign" && pendingSig && <img src={pendingSig} alt="Signature" />}
                    {quickMode === "stamp" && currentStamp.label}
                    {quickMode === "insert_image" && (
                      <div style={{ display: "grid", placeItems: "center", height: "100%", fontSize: 12, fontWeight: 600, color: "var(--blue)" }}>
                        Image Placement Box
                      </div>
                    )}
                    <div
                      className="resize-handle resize-handle-se"
                      onPointerDown={(e) => startOverlayDrag(e, "resize")}
                      onPointerMove={moveOverlayDrag}
                      onPointerUp={endOverlayDrag}
                      title="Drag to resize"
                    />
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>

          {/* Bottom Floating Quick Pill */}
          <div className="bottom-pill">
            <button type="button" className="chrome-btn" onClick={() => setRightTab("summary")}>
              <Sparkles size={14} color="#c084fc" /> Quick summary
            </button>
            <button
              type="button"
              className="chrome-btn"
              onClick={() => {
                setLeftOpen(true);
                setActiveTool("edit");
                activateMode("edit_content");
              }}
            >
              <FileEdit size={14} color="#38bdf8" /> Edit PDF
            </button>
            <button
              type="button"
              className="chrome-btn"
              onClick={() => {
                setLeftOpen(true);
                setActiveTool("stamp");
                activateMode("stamp");
              }}
            >
              <Stamp size={14} color="#4ade80" /> Add stamp
            </button>
            <button type="button" className="chrome-btn" onClick={() => setOrganizeGridOpen(true)}>
              <Grid2x2 size={14} color="#60a5fa" /> Organize
            </button>
            <button type="button" className="chrome-btn" onClick={handleCompare}>
              <GitCompare size={14} color="#f472b6" /> Compare
            </button>
          </div>
        </section>

        {/* Right Expandable Drawer */}
        {rightTab && (
          <aside className="right-drawer">
            <div className="drawer-header">
              <span>
                {rightTab === "thumbnails"
                  ? `Pages (${pages.length})`
                  : rightTab === "bookmarks"
                  ? "Bookmarks"
                  : rightTab === "forms"
                  ? "PDF Form Fields"
                  : rightTab === "preflight"
                  ? "Preflight Audit"
                  : rightTab === "metadata"
                  ? "Document Info"
                  : rightTab === "summary"
                  ? "Offline Summary"
                  : rightTab === "text"
                  ? "Extracted Text"
                  : `Search (${searchHits.length})`}
              </span>
              <button type="button" className="mini-btn" onClick={() => setRightTab(null)}>
                <X size={14} />
              </button>
            </div>

            {rightTab === "thumbnails" && (
              <div className="thumb-list">
                {pages.map((p, idx) => (
                  <div
                    key={p.id}
                    className={`thumb-card ${idx === activeIndex ? "active" : ""}`}
                    onClick={() => setActiveIndex(idx)}
                  >
                    <div className="thumb-preview">
                      {thumbnails[p.sourcePage] ? (
                        <img
                          src={thumbnails[p.sourcePage]}
                          alt={`Page ${p.sourcePage}`}
                          style={{ transform: `rotate(${p.rotateDelta}deg)` }}
                        />
                      ) : (
                        <span style={{ color: "#777", fontSize: 11 }}>Page {p.sourcePage}</span>
                      )}
                    </div>
                    <div className="thumb-footer">
                      <span>#{idx + 1}</span>
                      <div className="thumb-controls" onClick={(e) => e.stopPropagation()}>
                        <button type="button" className="mini-btn" disabled={idx === 0} onClick={() => movePage(idx, -1)}>
                          <ArrowUp size={12} />
                        </button>
                        <button type="button" className="mini-btn" disabled={idx === pages.length - 1} onClick={() => movePage(idx, 1)}>
                          <ArrowDown size={12} />
                        </button>
                        <button type="button" className="mini-btn" onClick={() => rotatePage(idx)}>
                          <RotateCw size={12} />
                        </button>
                        <button type="button" className="mini-btn" disabled={pages.length <= 1} onClick={() => deletePage(idx)}>
                          <Trash2 size={12} />
                        </button>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            )}

            {rightTab === "bookmarks" && (
              <div style={{ padding: 10, overflowY: "auto", display: "flex", flexDirection: "column", gap: 4 }}>
                {!bookmarks ? (
                  <p style={{ color: "var(--text-muted)", fontSize: 12 }}>Loading bookmarks…</p>
                ) : bookmarks.length === 0 ? (
                  <p style={{ color: "var(--text-muted)", fontSize: 12 }}>
                    This PDF has no embedded outline bookmarks.
                  </p>
                ) : (
                  bookmarks.map((bm, i) => (
                    <button
                      key={i}
                      type="button"
                      className="tool-row"
                      style={{ paddingLeft: 10 + bm.depth * 14, fontSize: 12 }}
                      onClick={() => {
                        if (bm.page_number) {
                          const idx = pages.findIndex((p) => p.sourcePage === bm.page_number);
                          if (idx >= 0) setActiveIndex(idx);
                        }
                      }}
                    >
                      <Bookmark size={12} color="var(--blue)" />
                      <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {bm.title}
                      </span>
                      {bm.page_number && (
                        <span style={{ color: "var(--text-muted)", fontSize: 11 }}>p.{bm.page_number}</span>
                      )}
                    </button>
                  ))
                )}
              </div>
            )}

            {rightTab === "forms" && (
              <div style={{ padding: 12, overflowY: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
                {!formFields ? (
                  <p style={{ color: "var(--text-muted)", fontSize: 12 }}>Scanning AcroForm fields…</p>
                ) : formFields.length === 0 ? (
                  <p style={{ color: "var(--text-muted)", fontSize: 12, lineHeight: 1.45 }}>
                    No interactive AcroForm fields detected in this PDF. Use <strong>Add Text</strong> or <strong>Fill &amp; Sign</strong> for flat forms.
                  </p>
                ) : (
                  <>
                    {formFields.map((f) => (
                      <div key={f.name}>
                        <label style={{ fontSize: 11.5, color: "var(--text-muted)", display: "block", marginBottom: 4 }}>
                          {f.name} ({f.field_type})
                        </label>
                        <input
                          className="input"
                          disabled={f.read_only}
                          value={formDraft[f.name] ?? ""}
                          onChange={(e) =>
                            setFormDraft((prev) => ({ ...prev, [f.name]: e.target.value }))
                          }
                        />
                      </div>
                    ))}
                    <button type="button" className="btn btn-primary" disabled={busy} onClick={handleSaveForms}>
                      <Check size={13} /> Fill Form Live
                    </button>
                  </>
                )}
              </div>
            )}

            {rightTab === "preflight" && (
              <div style={{ padding: 12, overflowY: "auto", display: "flex", flexDirection: "column", gap: 10, fontSize: 12 }}>
                {!preflight ? (
                  <p style={{ color: "var(--text-muted)" }}>Auditing PDF structure…</p>
                ) : (
                  <>
                    <div
                      style={{
                        padding: 12,
                        borderRadius: 8,
                        background: "var(--bg-input)",
                        border: "1px solid var(--border)",
                        textAlign: "center",
                      }}
                    >
                      <div style={{ fontSize: 28, fontWeight: 800, color: preflight.score >= 80 ? "#4ade80" : "#f59e0b" }}>
                        {preflight.score}/100
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>Print &amp; Archival Readiness</div>
                    </div>
                    <div><strong>Fonts:</strong> {preflight.font_count} ({preflight.unembedded_fonts.length} unembedded)</div>
                    <div><strong>Images:</strong> {preflight.image_count} ({preflight.low_res_images.length} low-res)</div>
                    <div><strong>Metadata:</strong> {preflight.has_metadata ? "Present" : "Stripped / Clean"}</div>
                    <div><strong>Encrypted:</strong> {preflight.encrypted ? "Yes" : "No"}</div>
                    {preflight.issues.length > 0 && (
                      <ul style={{ paddingLeft: 16, display: "flex", flexDirection: "column", gap: 6, color: "#fbbf24" }}>
                        {preflight.issues.map((issue, idx) => (
                          <li key={idx}>{issue}</li>
                        ))}
                      </ul>
                    )}
                  </>
                )}
              </div>
            )}

            {rightTab === "summary" && (
              <div style={{ padding: 12, display: "flex", flexDirection: "column", gap: 10, overflowY: "auto" }}>
                {summary ? (
                  <>
                    <div style={{ fontSize: 12, color: "#4ade80", fontWeight: 600 }}>
                      {summary.word_count} words · ~{summary.estimated_read_minutes} min read · {summary.page_count} pages
                    </div>
                    <ul style={{ paddingLeft: 16, display: "flex", flexDirection: "column", gap: 8, fontSize: 12.5, lineHeight: 1.45 }}>
                      {summary.key_points.map((pt, i) => (
                        <li key={i}>{pt}</li>
                      ))}
                    </ul>
                  </>
                ) : (
                  <p style={{ color: "var(--text-muted)", fontSize: 12 }}>Generating offline summary…</p>
                )}
              </div>
            )}

            {rightTab === "metadata" && (
              <div style={{ padding: 12, display: "flex", flexDirection: "column", gap: 8, fontSize: 12 }}>
                <div><strong>File:</strong> {meta.file_name}</div>
                <div><strong>Size:</strong> {formatBytes(meta.file_size_bytes)}</div>
                <div><strong>Pages:</strong> {meta.page_count}</div>
                <div><strong>PDF Version:</strong> {meta.pdf_version}</div>
                <div><strong>Encrypted:</strong> {meta.encrypted ? "Yes" : "No"}</div>
                {meta.title && <div><strong>Title:</strong> {meta.title}</div>}
                {meta.author && <div><strong>Author:</strong> {meta.author}</div>}
                {meta.creator && <div><strong>Creator:</strong> {meta.creator}</div>}
              </div>
            )}

            {rightTab === "text" && (
              <div style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8, flex: 1, minHeight: 0 }}>
                <button
                  type="button"
                  className="btn btn-square"
                  onClick={() => {
                    if (extractedText) {
                      navigator.clipboard.writeText(extractedText);
                      onStatus("ok", "Copied extracted text to clipboard.");
                    }
                  }}
                >
                  <Copy size={13} /> Copy All Text
                </button>
                <pre className="text-preview">
                  {extractedText ?? "Click Extract All Text to inspect selectable text."}
                </pre>
              </div>
            )}

            {rightTab === "search" && (
              <div style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8, overflowY: "auto" }}>
                {searchHits.length === 0 ? (
                  <p style={{ color: "var(--text-muted)", fontSize: 12 }}>No search results yet.</p>
                ) : (
                  searchHits.map((h) => (
                    <button
                      key={h.page_number}
                      type="button"
                      className="suggested-tile"
                      style={{ alignItems: "flex-start", textAlign: "left" }}
                      onClick={() => {
                        const idx = pages.findIndex((p) => p.sourcePage === h.page_number);
                        if (idx >= 0) setActiveIndex(idx);
                      }}
                    >
                      <strong>Page {h.page_number} ({h.match_count})</strong>
                      <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        …{h.snippet}…
                      </span>
                    </button>
                  ))
                )}
              </div>
            )}
          </aside>
        )}

        {/* Right Narrow Utility Rail */}
        <aside className="right-rail">
          <div className="rail-group">
            <button
              type="button"
              className={`rail-btn ${rightTab === "thumbnails" ? "active" : ""}`}
              title="Page Thumbnails"
              onClick={() => setRightTab((t) => (t === "thumbnails" ? null : "thumbnails"))}
            >
              <Layers size={16} />
            </button>
            <button
              type="button"
              className={`rail-btn ${rightTab === "bookmarks" ? "active" : ""}`}
              title="Bookmarks / Outline"
              onClick={() => setRightTab((t) => (t === "bookmarks" ? null : "bookmarks"))}
            >
              <Bookmark size={16} />
            </button>
            <button
              type="button"
              className={`rail-btn ${rightTab === "forms" ? "active" : ""}`}
              title="PDF Form Fields"
              onClick={() => setRightTab((t) => (t === "forms" ? null : "forms"))}
            >
              <ClipboardList size={16} />
            </button>
            <button
              type="button"
              className={`rail-btn ${rightTab === "preflight" ? "active" : ""}`}
              title="Preflight Print Audit"
              onClick={() => setRightTab((t) => (t === "preflight" ? null : "preflight"))}
            >
              <ShieldCheck size={16} />
            </button>
            <button
              type="button"
              className={`rail-btn ${rightTab === "metadata" ? "active" : ""}`}
              title="Document Properties"
              onClick={() => setRightTab((t) => (t === "metadata" ? null : "metadata"))}
            >
              <Info size={16} />
            </button>
            <button
              type="button"
              className={`rail-btn ${invertPageDark ? "active" : ""}`}
              title="Document Dark Mode (Invert Paper Colors)"
              onClick={() => setInvertPageDark((v) => !v)}
            >
              <Moon size={16} />
            </button>
          </div>

          <div className="rail-group">
            <input
              ref={pageJumpRef}
              className="page-pill-input"
              value={activeIndex + 1}
              onChange={(e) => {
                const n = Number(e.target.value);
                if (n >= 1 && n <= pages.length) setActiveIndex(n - 1);
              }}
              aria-label="Current page"
            />
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>{pages.length}</span>

            <button
              type="button"
              className="rail-btn"
              disabled={activeIndex <= 0}
              onClick={() => setActiveIndex((i) => Math.max(0, i - 1))}
              title="Previous page (PageUp)"
            >
              <ChevronUp size={16} />
            </button>
            <button
              type="button"
              className="rail-btn"
              disabled={activeIndex >= pages.length - 1}
              onClick={() => setActiveIndex((i) => Math.min(pages.length - 1, i + 1))}
              title="Next page (PageDown)"
            >
              <ChevronDown size={16} />
            </button>
            <button
              type="button"
              className="rail-btn"
              onClick={() => rotatePage(activeIndex)}
              title="Rotate page 90°"
            >
              <RotateCw size={15} />
            </button>
            <button
              type="button"
              className="rail-btn"
              onClick={() => setZoom((z) => Math.min(3.0, Number((z + 0.2).toFixed(2))))}
              title="Zoom in (Ctrl+=)"
            >
              <ZoomIn size={16} />
            </button>
            <button
              type="button"
              className="rail-btn"
              onClick={() => setZoom((z) => Math.max(0.5, Number((z - 0.2).toFixed(2))))}
              title="Zoom out (Ctrl+-)"
            >
              <ZoomOut size={16} />
            </button>
          </div>
        </aside>
      </div>

      {/* Full-Screen Drag-and-Drop Organize Pages Grid */}
      {organizeGridOpen && (
        <OrganizeGridView
          pages={pages}
          thumbnails={thumbnails}
          onReorder={(next) => {
            setPages(next);
            setDirtyOrder(true);
          }}
          onInsertBlankAfter={(afterPage) => void handleInsertBlankPage(afterPage)}
          onExtractSelected={(nums) => void handleExtractSelected(nums)}
          onSave={() => void handleSaveOrganizedLive()}
          onClose={() => setOrganizeGridOpen(false)}
        />
      )}

      <SignatureModal
        open={sigModalOpen}
        onClose={() => setSigModalOpen(false)}
        onConfirm={(png) => {
          setPendingSig(png);
          setQuickMode("sign");
        }}
      />

      {/* Visual Compare Diff Modal */}
      {compareReport && (
        <div className="modal-backdrop" onClick={() => setCompareReport(null)}>
          <div className="modal" style={{ width: 780, maxHeight: "88vh" }} onClick={(e) => e.stopPropagation()}>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <h3>
                Visual Compare — Page {compareReport.page_number} ({compareReport.diff_pixel_percent.toFixed(2)}% pixel diff)
              </h3>
              <button type="button" className="mini-btn" onClick={() => setCompareReport(null)}>
                <X size={16} />
              </button>
            </div>
            <p style={{ fontSize: 12, color: "var(--text-muted)" }}>
              Magenta pixels highlight visual differences between Document A ({compareReport.pages_a}p) and Document B ({compareReport.pages_b}p).
            </p>
            <div style={{ display: "grid", gridTemplateColumns: "1.3fr 1fr", gap: 12, overflow: "auto" }}>
              <div style={{ background: "#fff", borderRadius: 6, overflow: "hidden" }}>
                <img src={compareReport.diff_data_url} alt="Visual diff" style={{ width: "100%", display: "block" }} />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 12 }}>
                <strong style={{ color: "#4ade80" }}>Added Lines ({compareReport.added_lines.length})</strong>
                <pre className="text-preview" style={{ maxHeight: 160 }}>
                  {compareReport.added_lines.join("\n") || "(None)"}
                </pre>
                <strong style={{ color: "#f87171" }}>Removed Lines ({compareReport.removed_lines.length})</strong>
                <pre className="text-preview" style={{ maxHeight: 160 }}>
                  {compareReport.removed_lines.join("\n") || "(None)"}
                </pre>
              </div>
            </div>
            <div className="modal-actions">
              <button type="button" className="btn btn-primary" onClick={() => setCompareReport(null)}>
                Close
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
};
