import React, { useMemo, useState } from "react";
import {
  FolderPlus,
  Search,
  Sparkles,
  Combine,
  Trash2,
  FileText,
  ExternalLink,
  Files,
  BookOpen,
  HardDrive,
  CheckCircle2,
} from "lucide-react";
import {
  formatBytes,
  pdfApi,
  pickMultiplePdfs,
  pickSavePdf,
  type PdfMetadata,
  type PdfSummary,
  type SearchHit,
} from "../lib/api";

interface SpaceFile {
  meta: PdfMetadata;
  summary?: PdfSummary;
}

export interface PdfSpacesViewProps {
  onOpenPath: (path: string) => void;
  onStatus: (kind: "idle" | "ok" | "err", text: string) => void;
}

export const PdfSpacesView: React.FC<PdfSpacesViewProps> = ({
  onOpenPath,
  onStatus,
}) => {
  const [files, setFiles] = useState<SpaceFile[]>([]);
  const [query, setQuery] = useState("");
  const [crossHits, setCrossHits] = useState<
    Array<{ file: string; path: string; hits: SearchHit[] }>
  >([]);
  const [busy, setBusy] = useState(false);

  const stats = useMemo(() => {
    let totalPages = 0;
    let totalBytes = 0;
    let summarizedCount = 0;
    for (const f of files) {
      totalPages += f.meta.page_count;
      totalBytes += f.meta.file_size_bytes;
      if (f.summary) summarizedCount += 1;
    }
    return {
      totalFiles: files.length,
      totalPages,
      totalBytes,
      summarizedCount,
    };
  }, [files]);

  const handleAddFiles = async () => {
    const picked = await pickMultiplePdfs();
    if (picked.length === 0) return;
    setBusy(true);
    try {
      const added: SpaceFile[] = [];
      for (const p of picked) {
        if (files.some((f) => f.meta.file_path === p)) continue;
        const meta = await pdfApi.inspect(p);
        added.push({ meta });
      }
      setFiles((prev) => [...prev, ...added]);
      onStatus("ok", `Added ${added.length} PDF(s) to your local PDF Space.`);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSummarizeAll = async () => {
    if (files.length === 0) return;
    setBusy(true);
    try {
      const updated = await Promise.all(
        files.map(async (f) => ({
          ...f,
          summary: await pdfApi.summarizePdf(f.meta.file_path, 3),
        }))
      );
      setFiles(updated);
      onStatus(
        "ok",
        `Generated offline summaries across ${updated.length} file(s).`
      );
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCrossSearch = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!query.trim() || files.length === 0) return;
    setBusy(true);
    try {
      const results: Array<{ file: string; path: string; hits: SearchHit[] }> =
        [];
      for (const f of files) {
        const hits = await pdfApi.searchText(f.meta.file_path, query);
        if (hits.length > 0) {
          results.push({
            file: f.meta.file_name,
            path: f.meta.file_path,
            hits,
          });
        }
      }
      setCrossHits(results);
      onStatus(
        "ok",
        `Found matches across ${results.length} of ${files.length} document(s).`
      );
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCombineSpace = async () => {
    if (files.length < 2) {
      onStatus("err", "Add at least 2 PDFs to combine this PDF Space.");
      return;
    }
    const out = await pickSavePdf("paperbat-space-combined.pdf");
    if (!out) return;
    setBusy(true);
    try {
      const count = await pdfApi.merge(
        files.map((f) => f.meta.file_path),
        out
      );
      onStatus("ok", `Combined PDF Space (${count} pages) -> ${out}`);
      onOpenPath(out);
    } catch (err) {
      onStatus("err", String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="home-main" style={{ padding: "20px 28px 36px" }}>
      <div className="hero-banner" style={{ padding: "24px 26px" }}>
        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            flexWrap: "wrap",
            gap: 14,
          }}
        >
          <div>
            <h1
              style={{
                fontSize: 22,
                fontWeight: 750,
                color: "#ffffff",
                letterSpacing: "-0.02em",
              }}
            >
              PDF Spaces — Work Across Files (100% Offline)
            </h1>
            <p
              style={{
                color: "rgba(255, 255, 255, 0.84)",
                marginTop: 5,
                fontSize: 13,
                maxWidth: 660,
                lineHeight: 1.45,
              }}
            >
              Group multiple local PDFs to search across every document, generate offline key-point summaries, or combine into one master file.
            </p>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              onClick={handleAddFiles}
            >
              <FolderPlus size={14} /> Add PDFs to Space
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy || files.length === 0}
              onClick={handleSummarizeAll}
              style={{
                background: "rgba(255,255,255,0.14)",
                borderColor: "rgba(255,255,255,0.28)",
                color: "#ffffff",
              }}
            >
              <Sparkles size={14} /> Summarize All (Offline)
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy || files.length < 2}
              onClick={handleCombineSpace}
              style={{
                background: "rgba(255,255,255,0.14)",
                borderColor: "rgba(255,255,255,0.28)",
                color: "#ffffff",
              }}
            >
              <Combine size={14} /> Combine All
            </button>
          </div>
        </div>

        <form
          onSubmit={handleCrossSearch}
          style={{ display: "flex", gap: 8, alignItems: "center" }}
        >
          <input
            className="input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search a keyword across all PDFs in this Space…"
            style={{
              background: "rgba(16, 12, 18, 0.72)",
              borderColor: "rgba(255, 255, 255, 0.24)",
              color: "#ffffff",
            }}
          />
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || files.length === 0 || !query.trim()}
          >
            <Search size={14} /> Search Space
          </button>
        </form>
      </div>

      {/* Quick Stats Header */}
      <div className="spaces-stats-grid" aria-label="PDF Space statistics">
        <div className="spaces-stat-card">
          <div
            className="spaces-stat-icon"
            style={{ background: "var(--crimson-soft)", color: "var(--crimson-text)" }}
          >
            <Files size={18} />
          </div>
          <div>
            <div className="spaces-stat-value">{stats.totalFiles}</div>
            <div className="spaces-stat-label">Total Files</div>
          </div>
        </div>

        <div className="spaces-stat-card">
          <div
            className="spaces-stat-icon"
            style={{ background: "var(--blue-soft)", color: "var(--blue)" }}
          >
            <BookOpen size={18} />
          </div>
          <div>
            <div className="spaces-stat-value">{stats.totalPages}</div>
            <div className="spaces-stat-label">Total Pages</div>
          </div>
        </div>

        <div className="spaces-stat-card">
          <div
            className="spaces-stat-icon"
            style={{ background: "var(--purple-soft)", color: "var(--purple)" }}
          >
            <HardDrive size={18} />
          </div>
          <div>
            <div className="spaces-stat-value">
              {formatBytes(stats.totalBytes)}
            </div>
            <div className="spaces-stat-label">Total Size</div>
          </div>
        </div>

        <div className="spaces-stat-card">
          <div
            className="spaces-stat-icon"
            style={{ background: "var(--green-soft)", color: "var(--green-text)" }}
          >
            <CheckCircle2 size={18} />
          </div>
          <div>
            <div className="spaces-stat-value">
              {stats.summarizedCount} / {stats.totalFiles}
            </div>
            <div className="spaces-stat-label">Summarized</div>
          </div>
        </div>
      </div>

      {crossHits.length > 0 && (
        <section className="home-panel" style={{ marginTop: 16 }}>
          <div className="home-panel-header">
            <div>
              <h2>Cross-File Search Results</h2>
              <p className="home-panel-sub">
                Matched in {crossHits.length} of {files.length} document
                {files.length === 1 ? "" : "s"}
              </p>
            </div>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => setCrossHits([])}
            >
              Clear results
            </button>
          </div>
          <div>
            {crossHits.map((res) => (
              <div key={res.path} className="space-hit-row">
                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    alignItems: "center",
                    gap: 10,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <FileText size={15} color="var(--crimson-text)" />
                    <strong style={{ color: "var(--text)" }}>{res.file}</strong>
                    <span className="all-tools-category-count">
                      {res.hits.length} hit{res.hits.length === 1 ? "" : "s"}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => onOpenPath(res.path)}
                  >
                    <ExternalLink size={12} /> Open
                  </button>
                </div>
                {res.hits.slice(0, 4).map((h) => (
                  <div key={h.page_number} className="space-hit-snippet">
                    <strong style={{ color: "var(--text)" }}>
                      Page {h.page_number}:
                    </strong>{" "}
                    …{h.snippet}…
                  </div>
                ))}
              </div>
            ))}
          </div>
        </section>
      )}

      <section className="home-panel" style={{ marginTop: 16 }}>
        <div className="home-panel-header">
          <div>
            <h2>Files in Space ({files.length})</h2>
            <p className="home-panel-sub">
              All processing runs 100% locally — nothing ever leaves your machine
            </p>
          </div>
          {files.length > 0 && (
            <button
              type="button"
              className="btn btn-sm btn-danger"
              onClick={() => {
                setFiles([]);
                setCrossHits([]);
              }}
            >
              <Trash2 size={13} /> Clear Space
            </button>
          )}
        </div>

        {files.length === 0 ? (
          <div className="recent-empty-drop">
            <div className="recent-empty-icon">
              <FolderPlus size={22} />
            </div>
            <strong style={{ fontSize: 14, color: "var(--text)" }}>
              Your PDF Space is empty
            </strong>
            <p style={{ fontSize: 12.5, maxWidth: 380, lineHeight: 1.5 }}>
              Add two or more PDFs to run cross-document keyword searches, generate offline key-point summaries, or merge them into one file.
            </p>
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              onClick={handleAddFiles}
            >
              <FolderPlus size={14} /> Add PDFs to Space
            </button>
          </div>
        ) : (
          <div className="spaces-file-grid">
            {files.map((f) => (
              <div key={f.meta.file_path} className="space-file-card">
                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    alignItems: "flex-start",
                    gap: 8,
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 10,
                      minWidth: 0,
                      flex: 1,
                    }}
                  >
                    <div className="pdf-file-badge">PDF</div>
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div
                        className="recent-title"
                        title={f.meta.file_name}
                      >
                        {f.meta.file_name}
                      </div>
                      <div className="recent-sub">
                        {f.meta.page_count} page
                        {f.meta.page_count === 1 ? "" : "s"} ·{" "}
                        {formatBytes(f.meta.file_size_bytes)}
                      </div>
                    </div>
                  </div>
                  <div style={{ display: "flex", gap: 3, flexShrink: 0 }}>
                    <button
                      type="button"
                      className="mini-btn"
                      title="Open in tab"
                      aria-label={`Open ${f.meta.file_name}`}
                      onClick={() => onOpenPath(f.meta.file_path)}
                    >
                      <ExternalLink size={14} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn danger"
                      title="Remove from space"
                      aria-label={`Remove ${f.meta.file_name}`}
                      onClick={() =>
                        setFiles((prev) =>
                          prev.filter(
                            (x) => x.meta.file_path !== f.meta.file_path
                          )
                        )
                      }
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>

                {f.summary ? (
                  <div className="space-summary-box">
                    <div className="space-summary-meta">
                      {f.summary.word_count.toLocaleString()} words · ~
                      {f.summary.estimated_read_minutes} min read
                    </div>
                    <ul className="space-summary-list">
                      {f.summary.key_points.map((pt, i) => (
                        <li key={i}>{pt}</li>
                      ))}
                    </ul>
                  </div>
                ) : (
                  <div
                    style={{
                      fontSize: 11.5,
                      color: "var(--text-faint)",
                      paddingTop: 4,
                      borderTop: "1px solid var(--border-subtle)",
                    }}
                  >
                    Click <strong>Summarize All</strong> above to extract offline key points.
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
};
