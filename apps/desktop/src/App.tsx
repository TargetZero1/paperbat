import React, { useCallback, useEffect, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import {
  Home,
  Plus,
  X,
  ShieldCheck,
  Star,
  Menu,
  Layers,
  LayoutGrid,
  Sun,
  Moon,
  Upload,
  Keyboard,
} from "lucide-react";
import {
  formatBytes,
  pdfApi,
  pickImages,
  pickMultiplePdfs,
  pickOpenPdf,
  pickSavePdf,
  type PdfMetadata,
  type TemplateKind,
} from "./lib/api";
import { HomeView, type RecentFileEntry } from "./components/HomeView";
import { DocumentStudio, type StudioToolId } from "./components/DocumentStudio";
import { PdfSpacesView } from "./components/PdfSpacesView";
import { AllToolsView } from "./components/AllToolsView";

interface OpenTab {
  id: string;
  /** The user's real file path on disk (target for Ctrl+S Save) */
  originalPath: string;
  /** Current working PDF file path (temp snapshot after edits, or originalPath when clean) */
  meta: PdfMetadata;
  undoStack: string[];
  redoStack: string[];
  dirty: boolean;
  initialTool?: StudioToolId;
}

const RECENT_STORAGE_KEY = "paperbat.recent.v1";
const THEME_STORAGE_KEY = "paperbat.theme.v1";

function loadRecents(): RecentFileEntry[] {
  try {
    const raw = localStorage.getItem(RECENT_STORAGE_KEY);
    return raw ? (JSON.parse(raw) as RecentFileEntry[]) : [];
  } catch {
    return [];
  }
}

function loadTheme(): "dark" | "light" {
  try {
    return localStorage.getItem(THEME_STORAGE_KEY) === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}

export const App: React.FC = () => {
  const [tabs, setTabs] = useState<OpenTab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string>("home");
  const [recentFiles, setRecentFiles] = useState<RecentFileEntry[]>(loadRecents);
  const [theme, setTheme] = useState<"dark" | "light">(loadTheme);
  const [menuOpen, setMenuOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [dragHover, setDragHover] = useState(false);
  const [status, setStatus] = useState<{ kind: "idle" | "ok" | "err"; text: string }>({
    kind: "idle",
    text: "100% Free & Offline · Pure-Rust engine (hayro + lopdf) · Zero telemetry",
  });

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // ignore
    }
  }, [theme]);

  useEffect(() => {
    try {
      localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(recentFiles.slice(0, 30)));
    } catch {
      // ignore
    }
  }, [recentFiles]);

  const setStatusMsg = useCallback((kind: "idle" | "ok" | "err", text: string) => {
    setStatus({ kind, text });
  }, []);

  const openPathInTab = useCallback(
    async (path: string, initialTool: StudioToolId = null) => {
      const existing = tabs.find((t) => t.originalPath === path || t.meta.file_path === path);
      if (existing) {
        if (initialTool) {
          setTabs((prev) =>
            prev.map((t) => (t.id === existing.id ? { ...t, initialTool } : t))
          );
        }
        setActiveTabId(existing.id);
        return;
      }
      setStatusMsg("idle", "Opening PDF…");
      try {
        const meta = await pdfApi.inspect(path);
        const tabId = `tab-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
        setTabs((prev) => [
          ...prev,
          {
            id: tabId,
            originalPath: path,
            meta,
            undoStack: [],
            redoStack: [],
            dirty: false,
            initialTool,
          },
        ]);
        setActiveTabId(tabId);
        setRecentFiles((prev) => {
          const old = prev.find((r) => r.path === path);
          const entry: RecentFileEntry = {
            path,
            name: meta.file_name,
            pages: meta.page_count,
            sizeBytes: meta.file_size_bytes,
            openedAt: new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }),
            starred: old?.starred ?? false,
          };
          return [entry, ...prev.filter((r) => r.path !== path)];
        });
        setStatusMsg(
          "ok",
          `Opened ${meta.file_name} (${meta.page_count} pages · ${formatBytes(meta.file_size_bytes)})`
        );
      } catch (err) {
        setStatusMsg("err", String(err));
      }
    },
    [tabs, setStatusMsg]
  );

  // Native OS Drag-and-Drop (PDFs open directly; images auto-convert to PDF!)
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    getCurrentWebview()
      .onDragDropEvent(async (event) => {
        if (event.payload.type === "over" || event.payload.type === "enter") {
          setDragHover(true);
        } else if (event.payload.type === "leave") {
          setDragHover(false);
        } else if (event.payload.type === "drop") {
          setDragHover(false);
          const dropped = event.payload.paths ?? [];
          const pdfs = dropped.filter((p) => p.toLowerCase().endsWith(".pdf"));
          const imgs = dropped.filter((p) =>
            /\.(png|jpe?g|webp|bmp)$/i.test(p)
          );
          for (const pdf of pdfs) {
            await openPathInTab(pdf);
          }
          if (imgs.length > 0) {
            try {
              const out = await pdfApi.createTempOutput("dropped-images");
              await pdfApi.imagesToPdf(imgs, out);
              await openPathInTab(out);
              setStatusMsg("ok", `Converted ${imgs.length} dropped image(s) into a PDF.`);
            } catch (err) {
              setStatusMsg("err", String(err));
            }
          }
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri shell
      });
    return () => {
      if (unlisten) unlisten();
    };
  }, [openPathInTab, setStatusMsg]);

  const handleOpenFile = useCallback(async () => {
    setMenuOpen(false);
    const path = await pickOpenPdf();
    if (path) await openPathInTab(path);
  }, [openPathInTab]);

  // Open PDFs passed via Windows file association (double-click .pdf) & System Tray menu actions
  useEffect(() => {
    pdfApi
      .getStartupFiles()
      .then(async (paths) => {
        for (const p of paths) {
          await openPathInTab(p);
        }
      })
      .catch(() => {
        // outside Tauri
      });

    let unlistenOpen: (() => void) | null = null;
    let unlistenTray: (() => void) | null = null;

    listen<string>("open-pdf-file", (event) => {
      if (event.payload) void openPathInTab(event.payload);
    })
      .then((fn) => {
        unlistenOpen = fn;
      })
      .catch(() => {});

    listen<string>("tray-action", (event) => {
      if (event.payload === "open_pdf") void handleOpenFile();
      else if (event.payload === "combine_pdfs") void handleCombineFiles();
      else if (event.payload === "images_to_pdf") void handleImagesToPdf();
    })
      .then((fn) => {
        unlistenTray = fn;
      })
      .catch(() => {});

    return () => {
      if (unlistenOpen) unlistenOpen();
      if (unlistenTray) unlistenTray();
    };
  }, [openPathInTab, handleOpenFile]);

  // Global Acrobat Windows shortcuts: Ctrl+O, Ctrl+W, Ctrl+Tab, Ctrl+L (Fullscreen), Ctrl+Q (Quit), Ctrl+/ or ? (Shortcuts)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const typing =
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.tagName === "SELECT";

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "o") {
        e.preventDefault();
        void handleOpenFile();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "w") {
        if (tabs.some((t) => t.id === activeTabId)) {
          e.preventDefault();
          closeTab(activeTabId);
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key === "Tab" && tabs.length > 1) {
        e.preventDefault();
        const curIdx = tabs.findIndex((t) => t.id === activeTabId);
        const dir = e.shiftKey ? -1 : 1;
        const nextIdx = (curIdx + dir + tabs.length) % tabs.length;
        setActiveTabId(tabs[nextIdx].id);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "l") {
        e.preventDefault();
        const win = getCurrentWindow();
        win
          .isFullscreen()
          .then((fs) => win.setFullscreen(!fs))
          .catch(() => {});
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "q") {
        e.preventDefault();
        void pdfApi.quitApp();
      } else if (((e.ctrlKey || e.metaKey) && e.key === "/") || (!typing && e.key === "?")) {
        e.preventDefault();
        setShortcutsOpen((v) => !v);
      } else if (e.key === "Escape") {
        setShortcutsOpen(false);
        getCurrentWindow()
          .isFullscreen()
          .then((fs) => {
            if (fs) void getCurrentWindow().setFullscreen(false);
          })
          .catch(() => {});
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [handleOpenFile, tabs, activeTabId]);

  const handleQuickActionWithFile = async (tool: StudioToolId) => {
    const path = await pickOpenPdf();
    if (path) await openPathInTab(path, tool);
  };

  const handleCombineFiles = async () => {
    setMenuOpen(false);
    const picked = await pickMultiplePdfs();
    if (picked.length < 2) {
      if (picked.length === 1) setStatusMsg("err", "Pick at least 2 PDF files to combine.");
      return;
    }
    const out = await pickSavePdf("combined.pdf");
    if (!out) return;
    try {
      const count = await pdfApi.merge(picked, out);
      setStatusMsg("ok", `Combined ${picked.length} PDFs (${count} pages) -> ${out}`);
      await openPathInTab(out);
    } catch (err) {
      setStatusMsg("err", String(err));
    }
  };

  const handleImagesToPdf = async () => {
    setMenuOpen(false);
    const imgs = await pickImages();
    if (imgs.length === 0) return;
    const out = await pickSavePdf("created-from-images.pdf");
    if (!out) return;
    try {
      const count = await pdfApi.imagesToPdf(imgs, out);
      setStatusMsg("ok", `Created ${count}-page PDF -> ${out}`);
      await openPathInTab(out);
    } catch (err) {
      setStatusMsg("err", String(err));
    }
  };

  const handleCreateSample = async () => {
    setMenuOpen(false);
    try {
      const path = await pdfApi.createSample();
      await openPathInTab(path);
    } catch (err) {
      setStatusMsg("err", String(err));
    }
  };

  const handleCreateTemplate = async (kind: TemplateKind) => {
    setMenuOpen(false);
    try {
      const path = await pdfApi.createTemplate(kind);
      await openPathInTab(path, "edit");
    } catch (err) {
      setStatusMsg("err", String(err));
    }
  };

  // Route any of the 34 All Tools hub items smoothly
  const handleSelectAllTool = async (toolId: string) => {
    if (toolId === "spaces") {
      setActiveTabId("spaces");
      return;
    }
    if (toolId === "combine") {
      await handleCombineFiles();
      return;
    }
    if (toolId === "images_to_pdf") {
      await handleImagesToPdf();
      return;
    }
    if (toolId === "create_template") {
      await handleCreateTemplate("invoice");
      return;
    }

    const mapped: StudioToolId =
      toolId === "export_docx" ||
      toolId === "export_md" ||
      toolId === "export_html" ||
      toolId === "export_images"
        ? "export"
        : toolId === "split" || toolId === "insert_blank"
        ? "organize"
        : (toolId as StudioToolId);

    const lastDocTab = tabs[tabs.length - 1];
    if (lastDocTab) {
      setTabs((prev) =>
        prev.map((t) => (t.id === lastDocTab.id ? { ...t, initialTool: mapped } : t))
      );
      setActiveTabId(lastDocTab.id);
    } else {
      await handleQuickActionWithFile(mapped);
    }
  };

  // Live Undo / Redo / Save session handlers per tab
  const pushSnapshotForTab = useCallback(async (tabId: string, newWorkingPath: string) => {
    const updatedMeta = await pdfApi.inspect(newWorkingPath);
    setTabs((prev) =>
      prev.map((t) => {
        if (t.id !== tabId) return t;
        return {
          ...t,
          undoStack: [...t.undoStack.slice(-24), t.meta.file_path],
          redoStack: [],
          meta: {
            ...updatedMeta,
            file_name: t.meta.file_name,
          },
          dirty: true,
        };
      })
    );
  }, []);

  const handleUndoTab = useCallback(
    async (tabId: string) => {
      const tab = tabs.find((t) => t.id === tabId);
      if (!tab || tab.undoStack.length === 0) return;
      const prevPath = tab.undoStack[tab.undoStack.length - 1];
      const restoredMeta = await pdfApi.inspect(prevPath);
      setTabs((prev) =>
        prev.map((t) => {
          if (t.id !== tabId) return t;
          const nextUndo = t.undoStack.slice(0, -1);
          return {
            ...t,
            undoStack: nextUndo,
            redoStack: [...t.redoStack, t.meta.file_path],
            meta: { ...restoredMeta, file_name: t.meta.file_name },
            dirty: prevPath !== t.originalPath,
          };
        })
      );
      setStatusMsg("ok", "Undid last edit.");
    },
    [tabs, setStatusMsg]
  );

  const handleRedoTab = useCallback(
    async (tabId: string) => {
      const tab = tabs.find((t) => t.id === tabId);
      if (!tab || tab.redoStack.length === 0) return;
      const nextPath = tab.redoStack[tab.redoStack.length - 1];
      const restoredMeta = await pdfApi.inspect(nextPath);
      setTabs((prev) =>
        prev.map((t) => {
          if (t.id !== tabId) return t;
          return {
            ...t,
            undoStack: [...t.undoStack, t.meta.file_path],
            redoStack: t.redoStack.slice(0, -1),
            meta: { ...restoredMeta, file_name: t.meta.file_name },
            dirty: nextPath !== t.originalPath,
          };
        })
      );
      setStatusMsg("ok", "Redid edit.");
    },
    [tabs, setStatusMsg]
  );

  const handleSaveTab = useCallback(
    async (tabId: string, saveAs: boolean) => {
      const tab = tabs.find((t) => t.id === tabId);
      if (!tab) return;
      const target = saveAs
        ? await pickSavePdf(tab.meta.file_name)
        : tab.originalPath;
      if (!target) return;
      try {
        await pdfApi.copyFile(tab.meta.file_path, target);
        const savedMeta = await pdfApi.inspect(target);
        setTabs((prev) =>
          prev.map((t) =>
            t.id === tabId
              ? {
                  ...t,
                  originalPath: target,
                  meta: savedMeta,
                  dirty: false,
                }
              : t
          )
        );
        setStatusMsg("ok", `Saved PDF -> ${target}`);
      } catch (err) {
        setStatusMsg("err", `Save failed: ${err}`);
      }
    },
    [tabs, setStatusMsg]
  );

  const toggleStar = (path: string) => {
    setRecentFiles((prev) =>
      prev.map((r) => (r.path === path ? { ...r, starred: !r.starred } : r))
    );
  };

  const closeTab = (id: string) => {
    setTabs((prev) => {
      const next = prev.filter((t) => t.id !== id);
      if (activeTabId === id) {
        setActiveTabId(next.length > 0 ? next[next.length - 1].id : "home");
      }
      return next;
    });
  };

  const activeTab = tabs.find((t) => t.id === activeTabId) ?? null;

  return (
    <div className="app-shell" onClick={() => menuOpen && setMenuOpen(false)}>
      {/* Top Multi-Tab Chrome Bar */}
      <header className="chrome-bar">
        <div className="chrome-left">
          <div style={{ position: "relative" }} onClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              className="chrome-btn"
              onClick={() => setMenuOpen((o) => !o)}
            >
              <Menu size={15} /> Menu
            </button>
            {menuOpen && (
              <div className="dropdown-menu">
                <button type="button" onClick={handleOpenFile}>Open PDF… (Ctrl+O)</button>
                <button type="button" onClick={handleCombineFiles}>Combine PDFs…</button>
                <button type="button" onClick={handleImagesToPdf}>Create PDF from Images…</button>
                <button type="button" onClick={handleCreateSample}>Create Sample PDF</button>
                <div className="dropdown-divider" />
                <button type="button" onClick={() => handleCreateTemplate("invoice")}>New Invoice Template</button>
                <button type="button" onClick={() => handleCreateTemplate("resume")}>New Resume Template</button>
                <button type="button" onClick={() => handleCreateTemplate("meeting_notes")}>New Meeting Notes</button>
                <button type="button" onClick={() => handleCreateTemplate("flyer")}>New Event Flyer</button>
                <div className="dropdown-divider" />
                <button
                  type="button"
                  onClick={() => {
                    setTheme((t) => (t === "dark" ? "light" : "dark"));
                    setMenuOpen(false);
                  }}
                >
                  Switch to {theme === "dark" ? "Light Paper" : "Dark Studio"} Theme
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setShortcutsOpen(true);
                    setMenuOpen(false);
                  }}
                >
                  Keyboard Shortcuts (Ctrl+/)
                </button>
                <div className="dropdown-divider" />
                <button
                  type="button"
                  style={{ color: "var(--danger)" }}
                  onClick={() => void pdfApi.quitApp()}
                >
                  Quit Paperbat (Ctrl+Q)
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            className={`chrome-btn ${activeTabId === "home" ? "active" : ""}`}
            onClick={() => setActiveTabId("home")}
            title="Home"
          >
            <Home size={16} />
          </button>

          <button
            type="button"
            className={`chrome-btn ${activeTabId === "all-tools" ? "active" : ""}`}
            onClick={() => setActiveTabId("all-tools")}
            title="All 34 Free Tools"
          >
            <LayoutGrid size={15} /> All tools
          </button>

          <div className="doc-tabs">
            {tabs.map((tab) => {
              const isStarred = recentFiles.find((r) => r.path === tab.originalPath)?.starred;
              return (
                <div
                  key={tab.id}
                  className={`doc-tab ${tab.id === activeTabId ? "active" : ""}`}
                  onClick={() => setActiveTabId(tab.id)}
                >
                  <button
                    type="button"
                    className={`star-btn ${isStarred ? "starred" : ""}`}
                    style={{ padding: 0 }}
                    onClick={(e) => {
                      e.stopPropagation();
                      toggleStar(tab.originalPath);
                    }}
                  >
                    <Star size={12} fill={isStarred ? "currentColor" : "none"} />
                  </button>
                  <span className="doc-tab-name">
                    {tab.dirty ? "• " : ""}
                    {tab.meta.file_name}
                  </span>
                  <button
                    type="button"
                    className="doc-tab-close"
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(tab.id);
                    }}
                    aria-label={`Close ${tab.meta.file_name}`}
                  >
                    <X size={13} />
                  </button>
                </div>
              );
            })}
          </div>

          <button
            type="button"
            className={`chrome-btn spaces-pill ${activeTabId === "spaces" ? "active" : ""}`}
            onClick={() => setActiveTabId("spaces")}
          >
            <Layers size={14} color="#f472b6" /> Work across files
          </button>

          <button
            type="button"
            className="chrome-btn chrome-btn-outline"
            onClick={handleImagesToPdf}
          >
            <Plus size={14} /> Create
          </button>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            className="rail-btn"
            title="Acrobat Keyboard Shortcuts (? or Ctrl+/)"
            onClick={() => setShortcutsOpen(true)}
          >
            <Keyboard size={15} />
          </button>
          <button
            type="button"
            className="rail-btn"
            title={`Switch to ${theme === "dark" ? "Light Paper" : "Dark Studio"} theme`}
            onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
          >
            {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
          </button>
          <div className="free-pill">
            <ShieldCheck size={13} /> 100% Free · Offline Rust
          </div>
        </div>
      </header>

      {activeTabId === "spaces" ? (
        <PdfSpacesView onOpenPath={(p) => openPathInTab(p)} onStatus={setStatusMsg} />
      ) : activeTabId === "all-tools" ? (
        <AllToolsView
          onSelectTool={handleSelectAllTool}
          onClose={() => setActiveTabId(tabs.length > 0 ? tabs[tabs.length - 1].id : "home")}
        />
      ) : activeTab ? (
        <DocumentStudio
          key={activeTab.id}
          meta={activeTab.meta}
          initialTool={activeTab.initialTool}
          canUndo={activeTab.undoStack.length > 0}
          canRedo={activeTab.redoStack.length > 0}
          dirty={activeTab.dirty}
          onStatus={setStatusMsg}
          onPushSnapshot={(newPath) => pushSnapshotForTab(activeTab.id, newPath)}
          onUndo={() => handleUndoTab(activeTab.id)}
          onRedo={() => handleRedoTab(activeTab.id)}
          onSave={(saveAs) => handleSaveTab(activeTab.id, saveAs)}
        />
      ) : (
        <HomeView
          recentFiles={recentFiles}
          onOpenFile={handleOpenFile}
          onOpenPath={(p) => openPathInTab(p)}
          onOpenSpaces={() => setActiveTabId("spaces")}
          onOpenAllTools={() => setActiveTabId("all-tools")}
          onToggleStar={toggleStar}
          onCombineFiles={handleCombineFiles}
          onImagesToPdf={handleImagesToPdf}
          onCreateSample={handleCreateSample}
          onCreateTemplate={handleCreateTemplate}
          onQuickActionWithFile={handleQuickActionWithFile}
        />
      )}

      <footer className="status-bar">
        <span
          className={
            status.kind === "ok"
              ? "status-ok"
              : status.kind === "err"
              ? "status-err"
              : undefined
          }
        >
          {status.text}
        </span>
        <span>
          Paperbat v1.0 · MIT Open Source · <kbd>Ctrl+Z</kbd> Undo · <kbd>Ctrl+S</kbd> Save · <kbd>Ctrl+F</kbd> Find
        </span>
      </footer>

      {/* Acrobat-Compatible Keyboard Shortcuts Modal */}
      {shortcutsOpen && (
        <div className="modal-backdrop" onClick={() => setShortcutsOpen(false)}>
          <div className="modal" style={{ width: 640, maxHeight: "84vh", overflowY: "auto" }} onClick={(e) => e.stopPropagation()}>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <h3>Acrobat-Compatible Windows Shortcuts</h3>
              <button type="button" className="mini-btn" onClick={() => setShortcutsOpen(false)}>
                <X size={16} />
              </button>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 14, fontSize: 12.5 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <strong>File, Tabs &amp; Window</strong>
                <div><kbd>Ctrl+O</kbd> Open PDF</div>
                <div><kbd>Ctrl+S</kbd> / <kbd>Ctrl+Shift+S</kbd> Save / Save As</div>
                <div><kbd>Ctrl+P</kbd> Print</div>
                <div><kbd>Ctrl+W</kbd> Close active PDF tab</div>
                <div><kbd>Ctrl+Tab</kbd> Switch open PDF tabs</div>
                <div><kbd>Ctrl+L</kbd> Full Screen Reading Mode</div>
                <div><kbd>Ctrl+D</kbd> Document Properties</div>
                <div><kbd>F4</kbd> Toggle All Tools panel</div>
                <div><kbd>Ctrl+Q</kbd> Quit Paperbat (exits tray)</div>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <strong>Navigation, Zoom &amp; Tools</strong>
                <div><kbd>Home</kbd> / <kbd>End</kbd> First / Last Page</div>
                <div><kbd>PageUp</kbd> / <kbd>PageDown</kbd> Prev / Next Page</div>
                <div><kbd>Ctrl+Shift+N</kbd> Jump to Page Number</div>
                <div><kbd>Ctrl+1</kbd> / <kbd>Ctrl+2</kbd> / <kbd>Ctrl+0</kbd> 100% / Fit Width / Fit</div>
                <div><kbd>Ctrl+=</kbd> / <kbd>Ctrl+-</kbd> Zoom In / Zoom Out</div>
                <div><kbd>Ctrl+Shift+R</kbd> Rotate Page 90°</div>
                <div><kbd>Ctrl+F</kbd> Find text in PDF</div>
                <div><kbd>Ctrl+Z</kbd> / <kbd>Ctrl+Y</kbd> Undo / Redo live edit</div>
                <div><kbd>V</kbd> Select · <kbd>E</kbd> Edit · <kbd>S</kbd> Note · <kbd>U</kbd> Highlight · <kbd>D</kbd> Ink · <kbd>T</kbd> Text</div>
              </div>
            </div>
            <p style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              Tip: Closing the window keeps Paperbat lingering in the Windows System Tray for instant reopen. Right-click the tray icon for quick actions or press <kbd>Ctrl+Q</kbd> to exit fully.
            </p>
            <div className="modal-actions">
              <button type="button" className="btn btn-primary" onClick={() => setShortcutsOpen(false)}>
                Got it
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Native Drag-and-Drop Full-Window Overlay */}
      {dragHover && (
        <div className="dropzone-overlay">
          <div className="dropzone-card">
            <div className="dropzone-icon">
              <Upload size={28} />
            </div>
            <div className="dropzone-title">Drop PDF or Images to Open in Paperbat</div>
            <div className="dropzone-sub">
              PDFs open instantly in a new tab · PNG/JPG/WebP images convert automatically into a PDF
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
