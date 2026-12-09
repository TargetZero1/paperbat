import React, { useMemo, useState } from "react";
import {
  Clock,
  Star,
  FolderOpen,
  FilePlus2,
  Minimize2,
  FileOutput,
  PenTool,
  LayoutGrid,
  List,
  Lock,
  Search,
  Sparkles,
  Scissors,
  Images,
  ShieldCheck,
  HardDrive,
  Layers,
  LayoutTemplate,
  Wrench,
  ArrowRight,
  ExternalLink,
  UploadCloud,
} from "lucide-react";
import { formatBytes, type TemplateKind } from "../lib/api";

export interface RecentFileEntry {
  path: string;
  name: string;
  pages: number;
  sizeBytes: number;
  openedAt: string;
  starred: boolean;
}

export interface HomeViewProps {
  recentFiles: RecentFileEntry[];
  onOpenFile: () => void;
  onOpenPath: (path: string) => void;
  onOpenSpaces: () => void;
  onOpenAllTools?: () => void;
  onToggleStar: (path: string) => void;
  onCombineFiles: () => void;
  onImagesToPdf: () => void;
  onCreateSample: () => void;
  onCreateTemplate: (kind: TemplateKind) => void;
  onQuickActionWithFile: (
    tool: "compress" | "export" | "sign" | "organize" | "protect" | "edit"
  ) => void;
}

interface TemplateDef {
  kind: TemplateKind;
  title: string;
  subtitle: string;
  gradient: string;
  accent: string;
}

const TEMPLATES: TemplateDef[] = [
  {
    kind: "invoice",
    title: "Invoice",
    subtitle: "Clean billing sheet",
    gradient: "linear-gradient(135deg, #be123c, #e11d48)",
    accent: "#e11d48",
  },
  {
    kind: "resume",
    title: "Resume",
    subtitle: "Modern engineer CV",
    gradient: "linear-gradient(135deg, #1d4ed8, #0284c7)",
    accent: "#1d4ed8",
  },
  {
    kind: "meeting_notes",
    title: "Meeting Notes",
    subtitle: "Agenda & actions",
    gradient: "linear-gradient(135deg, #047857, #10b981)",
    accent: "#059669",
  },
  {
    kind: "flyer",
    title: "Event Flyer",
    subtitle: "Bold announcement",
    gradient: "linear-gradient(135deg, #6d28d9, #a855f7)",
    accent: "#7c3aed",
  },
];

const TemplateWireframe: React.FC<{ kind: TemplateKind; accent: string }> = ({
  kind,
  accent,
}) => {
  if (kind === "invoice") {
    return (
      <div className="tpl-sheet" aria-hidden="true">
        <div className="tpl-row-between">
          <div className="tpl-bar" style={{ width: "38%", background: accent }} />
          <div className="tpl-line tpl-line-dark" style={{ width: "22%" }} />
        </div>
        <div className="tpl-row-between" style={{ marginTop: 2 }}>
          <div style={{ width: "46%", display: "flex", flexDirection: "column", gap: 3 }}>
            <div className="tpl-line" style={{ width: "85%" }} />
            <div className="tpl-line tpl-line-light" style={{ width: "65%" }} />
          </div>
          <div style={{ width: "30%", display: "flex", flexDirection: "column", gap: 3, alignItems: "flex-end" }}>
            <div className="tpl-line" style={{ width: "90%" }} />
            <div className="tpl-line tpl-line-light" style={{ width: "60%" }} />
          </div>
        </div>
        <div className="tpl-table">
          <div className="tpl-row-between">
            <div className="tpl-line tpl-line-dark" style={{ width: "54%" }} />
            <div className="tpl-line tpl-line-dark" style={{ width: "18%" }} />
          </div>
          <div className="tpl-row-between">
            <div className="tpl-line tpl-line-light" style={{ width: "48%" }} />
            <div className="tpl-line" style={{ width: "16%" }} />
          </div>
          <div className="tpl-row-between">
            <div className="tpl-line tpl-line-light" style={{ width: "60%" }} />
            <div className="tpl-line" style={{ width: "20%" }} />
          </div>
          <div className="tpl-row-between" style={{ marginTop: 3 }}>
            <div />
            <div className="tpl-bar" style={{ width: "32%", height: 5, background: accent }} />
          </div>
        </div>
      </div>
    );
  }

  if (kind === "resume") {
    return (
      <div className="tpl-sheet" aria-hidden="true">
        <div className="tpl-row" style={{ gap: 6 }}>
          <div className="tpl-avatar" style={{ background: accent }} />
          <div style={{ flex: 1, display: "flex", flexDirection: "column", gap: 3 }}>
            <div className="tpl-bar" style={{ width: "62%", height: 5, background: "#0f172a" }} />
            <div className="tpl-line" style={{ width: "44%", background: accent, opacity: 0.7 }} />
          </div>
        </div>
        <div style={{ display: "grid", gridTemplateColumns: "0.75fr 1.25fr", gap: 6, marginTop: 4, flex: 1 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, borderRight: "1px solid #e2e8f0", paddingRight: 4 }}>
            <div className="tpl-line tpl-line-dark" style={{ width: "75%" }} />
            <div className="tpl-line tpl-line-light" style={{ width: "90%" }} />
            <div className="tpl-line tpl-line-light" style={{ width: "70%" }} />
            <div className="tpl-line tpl-line-dark" style={{ width: "65%", marginTop: 3 }} />
            <div className="tpl-line tpl-line-light" style={{ width: "85%" }} />
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <div className="tpl-line" style={{ width: "55%", background: accent }} />
            <div className="tpl-line" style={{ width: "96%" }} />
            <div className="tpl-line tpl-line-light" style={{ width: "88%" }} />
            <div className="tpl-line tpl-line-dark" style={{ width: "50%", marginTop: 2 }} />
            <div className="tpl-line tpl-line-light" style={{ width: "92%" }} />
          </div>
        </div>
      </div>
    );
  }

  if (kind === "meeting_notes") {
    return (
      <div className="tpl-sheet" aria-hidden="true">
        <div className="tpl-bar" style={{ width: "100%", height: 7, background: accent }} />
        <div className="tpl-row-between" style={{ marginTop: 1 }}>
          <div className="tpl-line tpl-line-dark" style={{ width: "52%" }} />
          <div className="tpl-line tpl-line-light" style={{ width: "24%" }} />
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 5, marginTop: 4 }}>
          {[82, 70, 88, 62].map((w, idx) => (
            <div key={idx} className="tpl-row" style={{ gap: 5 }}>
              <div
                className="tpl-check-dot"
                style={{ background: idx < 2 ? accent : "#cbd5e1" }}
              />
              <div className="tpl-line" style={{ width: `${w}%` }} />
            </div>
          ))}
        </div>
      </div>
    );
  }

  // flyer
  return (
    <div className="tpl-sheet" aria-hidden="true">
      <div
        className="tpl-flyer-hero"
        style={{ background: `linear-gradient(135deg, ${accent}, #c084fc)` }}
      >
        <div className="tpl-line" style={{ width: "68%", background: "rgba(255,255,255,0.92)" }} />
        <div className="tpl-line" style={{ width: "46%", background: "rgba(255,255,255,0.62)" }} />
      </div>
      <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 4, marginTop: 4 }}>
        <div className="tpl-line tpl-line-dark" style={{ width: "74%" }} />
        <div className="tpl-line tpl-line-light" style={{ width: "86%" }} />
        <div className="tpl-bar" style={{ width: "44%", height: 5, background: accent, marginTop: 3 }} />
      </div>
    </div>
  );
};

export const HomeView: React.FC<HomeViewProps> = ({
  recentFiles,
  onOpenFile,
  onOpenPath,
  onOpenSpaces,
  onOpenAllTools,
  onToggleStar,
  onCombineFiles,
  onImagesToPdf,
  onCreateSample,
  onCreateTemplate,
  onQuickActionWithFile,
}) => {
  const [nav, setNav] = useState<"recent" | "starred">("recent");
  const [search, setSearch] = useState("");
  const [viewMode, setViewMode] = useState<"list" | "grid">("list");

  const starredCount = useMemo(
    () => recentFiles.filter((f) => f.starred).length,
    [recentFiles]
  );

  const filteredFiles = useMemo(() => {
    const q = search.trim().toLowerCase();
    return recentFiles.filter((f) => {
      if (nav === "starred" && !f.starred) return false;
      if (q && !f.name.toLowerCase().includes(q) && !f.path.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [recentFiles, nav, search]);

  return (
    <div className="home-layout">
      <aside className="home-sidebar">
        <div className="brand-row">
          <img
            src="/logo.png"
            alt="Paperbat"
            style={{ width: 28, height: 28, borderRadius: 7, display: "block" }}
          />
          <span>Paperbat</span>
        </div>

        <div className="search-box">
          <Search size={14} />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search recent files…"
          />
        </div>

        <div>
          <button
            type="button"
            className={`nav-item ${nav === "recent" ? "active" : ""}`}
            onClick={() => setNav("recent")}
          >
            <Clock size={15} />
            <span>Recent</span>
            {recentFiles.length > 0 && (
              <span className="nav-item-badge">{recentFiles.length}</span>
            )}
          </button>
          <button
            type="button"
            className={`nav-item ${nav === "starred" ? "active" : ""}`}
            onClick={() => setNav("starred")}
          >
            <Star size={15} />
            <span>Starred</span>
            {starredCount > 0 && (
              <span className="nav-item-badge">{starredCount}</span>
            )}
          </button>
          <button type="button" className="nav-item" onClick={onOpenSpaces}>
            <Layers size={15} />
            <span>PDF Spaces</span>
          </button>
          {onOpenAllTools && (
            <button type="button" className="nav-item" onClick={onOpenAllTools}>
              <Wrench size={15} />
              <span>All tools</span>
              <span className="nav-item-badge">28+</span>
            </button>
          )}
        </div>

        <div className="nav-section-title">Files</div>
        <div>
          <button type="button" className="nav-item" onClick={onOpenFile}>
            <HardDrive size={15} /> My computer
          </button>
          <button type="button" className="nav-item" onClick={onImagesToPdf}>
            <Images size={15} /> Images to PDF
          </button>
          <button type="button" className="nav-item" onClick={onCreateSample}>
            <Sparkles size={15} /> Sample PDF
          </button>
        </div>

        <div className="nav-section-title">Free Templates</div>
        <div>
          {TEMPLATES.map((tpl) => (
            <button
              key={tpl.kind}
              type="button"
              className="nav-item"
              onClick={() => onCreateTemplate(tpl.kind)}
            >
              <LayoutTemplate size={14} /> {tpl.title}
            </button>
          ))}
        </div>

        <div className="sidebar-trust-card">
          <div className="sidebar-trust-title">
            <ShieldCheck size={14} /> 100% Free &amp; Offline
          </div>
          Zero paywalls, zero cloud uploads. Pure Rust PDF engine.
        </div>
      </aside>

      <main className="home-main">
        <section className="hero-banner">
          <h1 className="hero-title">What would you like to work on today?</h1>

          <div className="hero-cards">
            <div className="hero-card">
              <div>
                <h3>Get insights from your files in a PDF Space</h3>
                <p>Group multiple PDFs, search across all of them, and summarize offline.</p>
              </div>
              <div className="hero-card-actions">
                <button type="button" className="btn btn-primary" onClick={onOpenSpaces}>
                  Open PDF Space
                </button>
                <button type="button" className="btn" onClick={onCreateSample}>
                  <Sparkles size={13} /> Sample PDF
                </button>
              </div>
            </div>

            <div className="hero-card">
              <div>
                <h3>Compress &amp; stylize your PDF</h3>
                <p>Shrink heavy PDFs, add watermarks, stamps, headers, or Bates numbers.</p>
              </div>
              <div className="hero-card-actions">
                <button
                  type="button"
                  className="btn"
                  onClick={() => onQuickActionWithFile("compress")}
                >
                  Select a file
                </button>
              </div>
            </div>

            <div className="hero-card">
              <div>
                <h3>Edit, sign &amp; redact your PDF</h3>
                <p>Edit text in-place, add freehand ink, highlights, signatures, or black redactions.</p>
              </div>
              <div className="hero-card-actions">
                <button
                  type="button"
                  className="btn"
                  onClick={() => onQuickActionWithFile("edit")}
                >
                  Select a file
                </button>
              </div>
            </div>
          </div>
        </section>

        <div className="home-grid">
          <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
            <section className="home-panel">
              <div className="home-panel-header">
                <div>
                  <h2>Suggested tools</h2>
                  <p className="home-panel-sub">Every pro tool unlocked — zero subscriptions</p>
                </div>
                {onOpenAllTools ? (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={onOpenAllTools}
                  >
                    All tools <ArrowRight size={13} />
                  </button>
                ) : (
                  <span style={{ fontSize: 12, color: "var(--green-text)", fontWeight: 600 }}>
                    All 28+ tools unlocked
                  </span>
                )}
              </div>

              <div className="suggested-grid">
                <button type="button" className="suggested-tile" onClick={onCombineFiles}>
                  <div className="tile-icon" style={{ color: "#fb7185" }}>
                    <FilePlus2 size={20} />
                  </div>
                  <span>Combine files</span>
                </button>

                <button
                  type="button"
                  className="suggested-tile"
                  onClick={() => onQuickActionWithFile("compress")}
                >
                  <div className="tile-icon" style={{ color: "#f97316" }}>
                    <Minimize2 size={20} />
                  </div>
                  <span>Compress a PDF</span>
                </button>

                <button
                  type="button"
                  className="suggested-tile"
                  onClick={() => onQuickActionWithFile("export")}
                >
                  <div className="tile-icon" style={{ color: "#f43f5e" }}>
                    <FileOutput size={20} />
                  </div>
                  <span>Export PDF</span>
                </button>

                <button
                  type="button"
                  className="suggested-tile"
                  onClick={() => onQuickActionWithFile("sign")}
                >
                  <div className="tile-icon" style={{ color: "#a78bfa" }}>
                    <PenTool size={20} />
                  </div>
                  <span>Fill &amp; Sign</span>
                </button>

                <button
                  type="button"
                  className="suggested-tile"
                  onClick={() => onQuickActionWithFile("organize")}
                >
                  <div className="tile-icon" style={{ color: "#38bdf8" }}>
                    <Scissors size={20} />
                  </div>
                  <span>Organize pages</span>
                </button>

                <button
                  type="button"
                  className="suggested-tile"
                  onClick={() => onQuickActionWithFile("protect")}
                >
                  <div className="tile-icon" style={{ color: "#4ade80" }}>
                    <Lock size={20} />
                  </div>
                  <span>Protect PDF</span>
                </button>
              </div>
            </section>

            <section className="home-panel">
              <div className="home-panel-header">
                <div>
                  <h2>Create from a template</h2>
                  <p className="home-panel-sub">
                    Generated 100% offline in pure Rust — click to open &amp; edit
                  </p>
                </div>
              </div>
              <div className="template-grid">
                {TEMPLATES.map((tpl) => (
                  <button
                    key={tpl.kind}
                    type="button"
                    className="template-card"
                    onClick={() => onCreateTemplate(tpl.kind)}
                  >
                    <div className="tpl-preview" style={{ background: tpl.gradient }}>
                      <TemplateWireframe kind={tpl.kind} accent={tpl.accent} />
                    </div>
                    <div className="tpl-meta">
                      <strong>{tpl.title}</strong>
                      <span>{tpl.subtitle}</span>
                    </div>
                  </button>
                ))}
              </div>
            </section>
          </div>

          <section className="home-panel">
            <div className="home-panel-header">
              <div>
                <h2>{nav === "starred" ? "Starred files" : "Recent files"}</h2>
                <p className="home-panel-sub">
                  {filteredFiles.length === 0
                    ? "Drag & drop any PDF into the window to open instantly"
                    : `${filteredFiles.length} document${filteredFiles.length === 1 ? "" : "s"}`}
                </p>
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <button type="button" className="btn btn-sm" onClick={onOpenFile}>
                  <FolderOpen size={14} /> Open file
                </button>
                <button
                  type="button"
                  className={`rail-btn ${viewMode === "list" ? "active" : ""}`}
                  onClick={() => setViewMode("list")}
                  title="List view"
                  aria-label="List view"
                >
                  <List size={15} />
                </button>
                <button
                  type="button"
                  className={`rail-btn ${viewMode === "grid" ? "active" : ""}`}
                  onClick={() => setViewMode("grid")}
                  title="Grid view"
                  aria-label="Grid view"
                >
                  <LayoutGrid size={15} />
                </button>
              </div>
            </div>

            {filteredFiles.length === 0 ? (
              <div className="recent-empty-drop">
                <div className="recent-empty-icon">
                  <UploadCloud size={24} />
                </div>
                <strong style={{ fontSize: 14, color: "var(--text)" }}>
                  {nav === "starred"
                    ? "No starred PDFs yet"
                    : search.trim()
                    ? "No matching PDFs found"
                    : "Drop a PDF file anywhere to begin"}
                </strong>
                <p style={{ fontSize: 12, maxWidth: 320, lineHeight: 1.45 }}>
                  {nav === "starred"
                    ? "Click the star icon on any recent document to pin it here for instant access."
                    : "Open a local PDF with Ctrl+O, drag and drop files onto Paperbat, or try our built-in sample PDF."}
                </p>
                <div style={{ display: "flex", gap: 8, marginTop: 4, flexWrap: "wrap", justifyContent: "center" }}>
                  <button type="button" className="btn btn-primary" onClick={onOpenFile}>
                    <FolderOpen size={14} /> Open PDF <kbd>Ctrl+O</kbd>
                  </button>
                  <button type="button" className="btn" onClick={onCreateSample}>
                    <Sparkles size={14} /> Try Sample PDF
                  </button>
                </div>
              </div>
            ) : viewMode === "list" ? (
              <div className="recent-list">
                <div className="recent-header-row">
                  <span>NAME</span>
                  <span>PAGES · SIZE · ACTIONS</span>
                </div>
                {filteredFiles.map((f) => (
                  <div
                    key={f.path}
                    className="recent-row"
                    onClick={() => onOpenPath(f.path)}
                  >
                    <div className="recent-row-left">
                      <div className="pdf-file-badge">PDF</div>
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div className="recent-title-row">
                          <span className="recent-title">{f.name}</span>
                          {f.starred && (
                            <span className="starred-pill">
                              <Star size={10} fill="currentColor" /> Starred
                            </span>
                          )}
                        </div>
                        <div className="recent-sub" title={f.path}>
                          Opened {f.openedAt} · {f.path}
                        </div>
                      </div>
                    </div>

                    <div className="recent-row-right">
                      <span className="recent-meta-col">
                        {f.pages}p · {formatBytes(f.sizeBytes)}
                      </span>
                      <div className={`recent-quick-actions ${f.starred ? "has-star" : ""}`}>
                        <button
                          type="button"
                          className="mini-btn"
                          title="Open in tab"
                          onClick={(e) => {
                            e.stopPropagation();
                            onOpenPath(f.path);
                          }}
                        >
                          <ExternalLink size={14} />
                        </button>
                        <button
                          type="button"
                          className={`star-btn ${f.starred ? "starred" : ""}`}
                          onClick={(e) => {
                            e.stopPropagation();
                            onToggleStar(f.path);
                          }}
                          title={f.starred ? "Remove star" : "Star file"}
                          aria-label={f.starred ? "Remove star" : "Star file"}
                        >
                          <Star size={15} fill={f.starred ? "currentColor" : "none"} />
                        </button>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              <div className="suggested-grid">
                {filteredFiles.map((f) => (
                  <div
                    key={f.path}
                    role="button"
                    tabIndex={0}
                    className="suggested-tile"
                    style={{ position: "relative" }}
                    onClick={() => onOpenPath(f.path)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        onOpenPath(f.path);
                      }
                    }}
                  >
                    <button
                      type="button"
                      className={`star-btn ${f.starred ? "starred" : ""}`}
                      style={{ position: "absolute", top: 6, right: 6 }}
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleStar(f.path);
                      }}
                      title={f.starred ? "Remove star" : "Star file"}
                    >
                      <Star size={13} fill={f.starred ? "currentColor" : "none"} />
                    </button>
                    <div className="pdf-file-badge">PDF</div>
                    <span
                      style={{
                        maxWidth: "100%",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                      title={f.name}
                    >
                      {f.name}
                    </span>
                    <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {f.pages}p · {formatBytes(f.sizeBytes)}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>
      </main>
    </div>
  );
};
