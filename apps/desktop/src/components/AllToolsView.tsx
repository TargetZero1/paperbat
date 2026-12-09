import React, { useMemo, useState } from "react";
import {
  FileEdit,
  Type,
  MessageSquarePlus,
  Highlighter,
  Pencil,
  Stamp,
  Droplets,
  ImagePlus,
  FileText,
  FileCode2,
  Globe,
  Image as ImageIcon,
  Images,
  LayoutTemplate,
  Combine,
  LayoutGrid,
  Scissors,
  Split,
  Minimize2,
  Crop,
  FilePlus,
  Hash,
  PenTool,
  ClipboardList,
  Lock,
  Unlock,
  EyeOff,
  ShieldOff,
  GitCompare,
  Printer,
  Bookmark,
  AlignLeft,
  Layers,
  Sparkles,
  Search,
  X,
  ArrowLeft,
  ShieldCheck,
} from "lucide-react";

export interface AllToolsViewProps {
  onSelectTool: (toolId: string) => void;
  onClose?: () => void;
}

export interface AllToolItem {
  id: string;
  label: string;
  description: string;
  color: string;
  keywords: string[];
  icon: React.FC<{ size?: number }>;
}

export interface AllToolCategory {
  id: string;
  title: string;
  tools: AllToolItem[];
}

export const ALL_TOOLS_CATEGORIES: AllToolCategory[] = [
  {
    id: "edit",
    title: "Edit & Annotate",
    tools: [
      {
        id: "edit",
        label: "Edit PDF",
        description: "Edit existing text and images in-place directly on the page.",
        color: "#38bdf8",
        keywords: ["edit", "text", "image", "in-place", "replace", "modify"],
        icon: FileEdit,
      },
      {
        id: "add_text",
        label: "Add Text Box",
        description: "Insert crisp custom text blocks anywhere on any page.",
        color: "#60a5fa",
        keywords: ["type", "text", "box", "label", "write"],
        icon: Type,
      },
      {
        id: "comment",
        label: "Sticky Note Comment",
        description: "Pin review comments and feedback notes to exact coordinates.",
        color: "#f59e0b",
        keywords: ["note", "sticky", "comment", "review", "annotation"],
        icon: MessageSquarePlus,
      },
      {
        id: "highlight",
        label: "Highlight",
        description: "Draw translucent marker highlights over important passages.",
        color: "#eab308",
        keywords: ["highlight", "marker", "yellow", "annotate"],
        icon: Highlighter,
      },
      {
        id: "draw",
        label: "Freehand Ink Draw",
        description: "Sketch smooth vector ink annotations with custom colors.",
        color: "#fb7185",
        keywords: ["draw", "ink", "pen", "freehand", "sketch"],
        icon: Pencil,
      },
      {
        id: "stamp",
        label: "Add Stamp",
        description: "Place APPROVED, CONFIDENTIAL, DRAFT, or PAID visual stamps.",
        color: "#ef4444",
        keywords: ["stamp", "approved", "confidential", "draft", "paid"],
        icon: Stamp,
      },
      {
        id: "watermark",
        label: "Add Watermark",
        description: "Apply tiled or centered diagonal text watermarks across pages.",
        color: "#22d3ee",
        keywords: ["watermark", "branding", "diagonal", "opacity"],
        icon: Droplets,
      },
      {
        id: "insert_image",
        label: "Insert Image",
        description: "Embed PNG or JPEG graphics and logos onto any PDF page.",
        color: "#a78bfa",
        keywords: ["image", "photo", "logo", "picture", "png", "jpeg"],
        icon: ImagePlus,
      },
    ],
  },
  {
    id: "create",
    title: "Create & Convert",
    tools: [
      {
        id: "export_docx",
        label: "Export to Word (.docx)",
        description: "Convert PDF content into an editable Microsoft Word document.",
        color: "#2563eb",
        keywords: ["word", "docx", "convert", "export", "document"],
        icon: FileText,
      },
      {
        id: "export_md",
        label: "Export to Markdown (.md)",
        description: "Extract structured Markdown text ready for docs and notes.",
        color: "#10b981",
        keywords: ["markdown", "md", "notes", "obsidian", "export"],
        icon: FileCode2,
      },
      {
        id: "export_html",
        label: "Export to HTML",
        description: "Export clean web-ready HTML with preserved document structure.",
        color: "#f97316",
        keywords: ["html", "web", "browser", "export"],
        icon: Globe,
      },
      {
        id: "export_images",
        label: "Export to PNG / JPEG",
        description: "Render every PDF page as crisp high-DPI PNG or JPEG images.",
        color: "#f43f5e",
        keywords: ["png", "jpeg", "jpg", "image", "render", "raster"],
        icon: ImageIcon,
      },
      {
        id: "images_to_pdf",
        label: "Images to PDF",
        description: "Bundle multiple PNG or JPEG photos into a single clean PDF.",
        color: "#8b5cf6",
        keywords: ["create", "images", "photos", "scan", "convert"],
        icon: Images,
      },
      {
        id: "create_template",
        label: "Create from Template",
        description: "Generate Invoice, Resume, Meeting Notes, or Event Flyer offline.",
        color: "#ec4899",
        keywords: ["template", "invoice", "resume", "flyer", "meeting"],
        icon: LayoutTemplate,
      },
    ],
  },
  {
    id: "organize",
    title: "Organize & Assemble",
    tools: [
      {
        id: "combine",
        label: "Combine Files (Merge)",
        description: "Merge two or more PDFs into one unified document locally.",
        color: "#fb7185",
        keywords: ["merge", "combine", "join", "bind", "append"],
        icon: Combine,
      },
      {
        id: "organize",
        label: "Organize Pages Grid",
        description: "Visually reorder, rotate, duplicate, or delete pages in a grid.",
        color: "#38bdf8",
        keywords: ["organize", "reorder", "rotate", "delete", "grid", "pages"],
        icon: LayoutGrid,
      },
      {
        id: "split",
        label: "Split / Extract Pages",
        description: "Pull specific page ranges out into a new standalone PDF.",
        color: "#0ea5e9",
        keywords: ["split", "extract", "range", "separate"],
        icon: Scissors,
      },
      {
        id: "burst",
        label: "Burst Into Chunks",
        description: "Automatically split a large PDF into equal multi-page chunks.",
        color: "#14b8a6",
        keywords: ["burst", "chunk", "batch", "divide"],
        icon: Split,
      },
      {
        id: "compress",
        label: "Compress PDF",
        description: "Reduce file size with fast, lossless, or balanced compression.",
        color: "#f97316",
        keywords: ["compress", "shrink", "optimize", "size", "reduce"],
        icon: Minimize2,
      },
      {
        id: "crop",
        label: "Crop Pages",
        description: "Trim excess whitespace and adjust page margins cleanly.",
        color: "#84cc16",
        keywords: ["crop", "trim", "margin", "resize"],
        icon: Crop,
      },
      {
        id: "insert_blank",
        label: "Insert Blank Page",
        description: "Add a fresh blank sheet after any page in your document.",
        color: "#6366f1",
        keywords: ["blank", "insert", "add page", "new page"],
        icon: FilePlus,
      },
      {
        id: "bates",
        label: "Headers / Footers & Bates",
        description: "Stamp page numbers, custom headers, footers, or legal Bates IDs.",
        color: "#a855f7",
        keywords: ["header", "footer", "bates", "numbering", "legal"],
        icon: Hash,
      },
    ],
  },
  {
    id: "sign_secure",
    title: "Sign & Secure",
    tools: [
      {
        id: "sign",
        label: "Fill & Sign",
        description: "Draw or type a transparent signature and place it anywhere.",
        color: "#a78bfa",
        keywords: ["sign", "signature", "draw", "type", "autograph"],
        icon: PenTool,
      },
      {
        id: "forms",
        label: "Fill PDF Forms",
        description: "Inspect and fill interactive AcroForm fields and checkboxes.",
        color: "#3b82f6",
        keywords: ["form", "acroform", "fields", "fill", "checkbox"],
        icon: ClipboardList,
      },
      {
        id: "protect",
        label: "Protect PDF (AES-256)",
        description: "Encrypt your PDF with strong password protection offline.",
        color: "#22c55e",
        keywords: ["protect", "encrypt", "password", "aes", "lock", "security"],
        icon: Lock,
      },
      {
        id: "unlock",
        label: "Unlock PDF",
        description: "Remove password protection from a PDF you have access to.",
        color: "#eab308",
        keywords: ["unlock", "decrypt", "remove password"],
        icon: Unlock,
      },
      {
        id: "redact",
        label: "Redact PDF",
        description: "Permanently black out sensitive regions before sharing.",
        color: "#ef4444",
        keywords: ["redact", "blackout", "privacy", "censor", "sensitive"],
        icon: EyeOff,
      },
      {
        id: "sanitize",
        label: "Sanitize Hidden Metadata",
        description: "Strip author names, tool history, and hidden metadata tags.",
        color: "#14b8a6",
        keywords: ["sanitize", "metadata", "clean", "privacy", "strip"],
        icon: ShieldOff,
      },
    ],
  },
  {
    id: "review",
    title: "Review & Inspect",
    tools: [
      {
        id: "compare",
        label: "Compare Files (Visual Diff)",
        description: "Compare two PDF revisions side by side to spot every change.",
        color: "#f43f5e",
        keywords: ["compare", "diff", "changes", "revisions", "visual"],
        icon: GitCompare,
      },
      {
        id: "preflight",
        label: "Preflight Print Audit",
        description: "Inspect fonts, page sizes, color spaces, and print readiness.",
        color: "#f59e0b",
        keywords: ["preflight", "print", "audit", "fonts", "inspect"],
        icon: Printer,
      },
      {
        id: "bookmarks",
        label: "Bookmarks & Outline",
        description: "Browse and jump through the document table of contents.",
        color: "#06b6d4",
        keywords: ["bookmarks", "outline", "toc", "chapters", "navigation"],
        icon: Bookmark,
      },
      {
        id: "text",
        label: "Extract All Text",
        description: "Pull clean plain text from every page for copying or analysis.",
        color: "#60a5fa",
        keywords: ["extract", "text", "plain", "copy", "ocr"],
        icon: AlignLeft,
      },
    ],
  },
  {
    id: "ai_offline",
    title: "AI & Multi-File (100% Offline)",
    tools: [
      {
        id: "spaces",
        label: "PDF Spaces",
        description: "Group multiple PDFs to cross-search, summarize, and combine locally.",
        color: "#ec4899",
        keywords: ["spaces", "multi-file", "collection", "cross-search", "workspace"],
        icon: Layers,
      },
      {
        id: "summary",
        label: "Offline Quick Summary",
        description: "Extract key sentences, word counts, and read time — zero cloud.",
        color: "#a855f7",
        keywords: ["summary", "ai", "offline", "key points", "tldr", "insights"],
        icon: Sparkles,
      },
    ],
  },
];

export const AllToolsView: React.FC<AllToolsViewProps> = ({
  onSelectTool,
  onClose,
}) => {
  const [query, setQuery] = useState("");
  const [activeCategory, setActiveCategory] = useState<string>("all");

  const totalCount = useMemo(
    () => ALL_TOOLS_CATEGORIES.reduce((sum, cat) => sum + cat.tools.length, 0),
    []
  );

  const filteredCategories = useMemo(() => {
    const q = query.trim().toLowerCase();
    return ALL_TOOLS_CATEGORIES.filter(
      (cat) => activeCategory === "all" || cat.id === activeCategory
    )
      .map((cat) => {
        if (!q) return cat;
        const matched = cat.tools.filter(
          (tool) =>
            tool.label.toLowerCase().includes(q) ||
            tool.description.toLowerCase().includes(q) ||
            cat.title.toLowerCase().includes(q) ||
            tool.keywords.some((kw) => kw.includes(q))
        );
        return { ...cat, tools: matched };
      })
      .filter((cat) => cat.tools.length > 0);
  }, [query, activeCategory]);

  const matchCount = useMemo(
    () => filteredCategories.reduce((sum, cat) => sum + cat.tools.length, 0),
    [filteredCategories]
  );

  return (
    <div className="all-tools-page">
      <div className="all-tools-container">
        <header className="all-tools-header">
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
              {onClose && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={onClose}
                  title="Back"
                >
                  <ArrowLeft size={14} /> Back
                </button>
              )}
              <h1 className="all-tools-title">All Tools</h1>
              <span className="free-pill">
                <ShieldCheck size={12} /> {totalCount} Free Offline Tools
              </span>
            </div>
            <p className="all-tools-subtitle">
              Every editing, conversion, security, and inspection tool runs locally in Rust — no account or paywall.
            </p>
          </div>

          {onClose && (
            <button
              type="button"
              className="rail-btn"
              onClick={onClose}
              title="Close All Tools"
              aria-label="Close All Tools"
            >
              <X size={16} />
            </button>
          )}
        </header>

        <div className="all-tools-controls">
          <div className="all-tools-search">
            <Search size={15} />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search tools (e.g. sign, merge, docx, redact, bates)…"
              autoFocus
            />
            {query && (
              <button
                type="button"
                className="all-tools-clear-btn"
                onClick={() => setQuery("")}
                aria-label="Clear search"
              >
                <X size={14} />
              </button>
            )}
          </div>

          <div className="all-tools-pills" role="tablist" aria-label="Tool categories">
            <button
              type="button"
              role="tab"
              aria-selected={activeCategory === "all"}
              className={`all-tools-pill ${activeCategory === "all" ? "active" : ""}`}
              onClick={() => setActiveCategory("all")}
            >
              All ({totalCount})
            </button>
            {ALL_TOOLS_CATEGORIES.map((cat) => (
              <button
                key={cat.id}
                type="button"
                role="tab"
                aria-selected={activeCategory === cat.id}
                className={`all-tools-pill ${activeCategory === cat.id ? "active" : ""}`}
                onClick={() => setActiveCategory(cat.id)}
              >
                {cat.title}
              </button>
            ))}
          </div>
        </div>

        {query.trim() && (
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            Showing <strong>{matchCount}</strong> tool{matchCount === 1 ? "" : "s"} matching &ldquo;{query.trim()}&rdquo;
          </div>
        )}

        {filteredCategories.length === 0 ? (
          <div className="all-tools-empty">
            <Search size={26} style={{ opacity: 0.5 }} />
            <strong style={{ color: "var(--text)", fontSize: 14 }}>
              No tools match &ldquo;{query}&rdquo;
            </strong>
            <p style={{ fontSize: 12.5 }}>
              Try searching for &ldquo;merge&rdquo;, &ldquo;sign&rdquo;, &ldquo;word&rdquo;, &ldquo;compress&rdquo;, or &ldquo;redact&rdquo;.
            </p>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                setQuery("");
                setActiveCategory("all");
              }}
            >
              Reset filters
            </button>
          </div>
        ) : (
          filteredCategories.map((cat) => (
            <section key={cat.id} className="all-tools-category">
              <div className="all-tools-category-header">
                <h2>{cat.title}</h2>
                <span className="all-tools-category-count">{cat.tools.length}</span>
              </div>
              <div className="all-tools-grid">
                {cat.tools.map((tool) => {
                  const Icon = tool.icon;
                  return (
                    <button
                      key={tool.id}
                      type="button"
                      className="all-tools-card"
                      onClick={() => onSelectTool(tool.id)}
                    >
                      <div
                        className="all-tools-card-icon"
                        style={{ color: tool.color }}
                      >
                        <Icon size={19} />
                      </div>
                      <div className="all-tools-card-body">
                        <span className="all-tools-card-title">{tool.label}</span>
                        <span className="all-tools-card-desc">{tool.description}</span>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          ))
        )}
      </div>
    </div>
  );
};
