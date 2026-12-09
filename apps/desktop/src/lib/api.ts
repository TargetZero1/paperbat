import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";

export interface PageInfo {
  page_number: number;
  width_pt: number;
  height_pt: number;
  rotation: number;
}

export interface PdfMetadata {
  file_name: string;
  file_path: string;
  file_size_bytes: number;
  pdf_version: string;
  page_count: number;
  encrypted: boolean;
  title: string | null;
  author: string | null;
  subject: string | null;
  creator: string | null;
  pages: PageInfo[];
}

export interface RenderedPage {
  page_number: number;
  width: number;
  height: number;
  data_url: string;
}

export interface PageTransform {
  source_page: number;
  rotate_delta: number;
}

export type CompressPreset = "light" | "balanced" | "extreme";

export interface CompressionReport {
  original_bytes: number;
  compressed_bytes: number;
  saved_bytes: number;
  reduction_percent: number;
  images_recompressed: number;
}

export interface NormalizedRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface RgbColor {
  r: number;
  g: number;
  b: number;
}

export interface SearchHit {
  page_number: number;
  snippet: string;
  match_count: number;
}

export interface NormPoint {
  x: number;
  y: number;
}

export interface CropMargins {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

export interface HeaderFooterConfig {
  header_text: string | null;
  footer_text: string | null;
  include_page_numbers: boolean;
  bates_prefix: string | null;
  bates_start: number;
  font_size: number;
}

export interface CompareReport {
  page_number: number;
  pages_a: number;
  pages_b: number;
  diff_pixel_percent: number;
  diff_data_url: string;
  added_lines: string[];
  removed_lines: string[];
}

export interface PdfSummary {
  word_count: number;
  estimated_read_minutes: number;
  page_count: number;
  key_points: string[];
}

export type TemplateKind = "invoice" | "resume" | "meeting_notes" | "flyer";

export interface EditableTextBlock {
  op_index: number;
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
  pdf_x: number;
  pdf_y: number;
  font_name: string;
  font_size: number;
}

export interface EditableImageBlock {
  op_index: number;
  xobject_name: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PageEditableContent {
  page_number: number;
  page_width_pt: number;
  page_height_pt: number;
  text_blocks: EditableTextBlock[];
  image_blocks: EditableImageBlock[];
}

export interface BookmarkItem {
  title: string;
  page_number: number | null;
  depth: number;
}

export interface FormFieldInfo {
  name: string;
  field_type: string;
  value: string;
  read_only: boolean;
}

export interface PreflightReport {
  pdf_version: string;
  page_count: number;
  file_size_bytes: number;
  encrypted: boolean;
  font_count: number;
  unembedded_fonts: string[];
  image_count: number;
  low_res_images: string[];
  has_metadata: boolean;
  issues: string[];
  score: number;
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(2)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

export async function pickOpenPdf(): Promise<string | null> {
  const res = await open({
    multiple: false,
    filters: [{ name: "PDF Documents", extensions: ["pdf"] }],
  });
  return typeof res === "string" ? res : null;
}

export async function pickMultiplePdfs(): Promise<string[]> {
  const res = await open({
    multiple: true,
    filters: [{ name: "PDF Documents", extensions: ["pdf"] }],
  });
  if (Array.isArray(res)) return res;
  if (typeof res === "string") return [res];
  return [];
}

export async function pickImages(): Promise<string[]> {
  const res = await open({
    multiple: true,
    filters: [
      { name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] },
    ],
  });
  if (Array.isArray(res)) return res;
  if (typeof res === "string") return [res];
  return [];
}

export async function pickSingleImage(): Promise<string | null> {
  const res = await open({
    multiple: false,
    filters: [
      { name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] },
    ],
  });
  return typeof res === "string" ? res : null;
}

export async function pickOutputDir(): Promise<string | null> {
  const res = await open({ directory: true, multiple: false });
  return typeof res === "string" ? res : null;
}

export async function pickSavePdf(defaultName: string): Promise<string | null> {
  return await save({
    defaultPath: defaultName,
    filters: [{ name: "PDF Document", extensions: ["pdf"] }],
  });
}

export async function pickSaveWithExt(
  defaultName: string,
  filterName: string,
  ext: string
): Promise<string | null> {
  return await save({
    defaultPath: defaultName,
    filters: [{ name: filterName, extensions: [ext] }],
  });
}

export const pdfApi = {
  getStartupFiles: () => invoke<string[]>("cmd_get_startup_files"),
  quitApp: () => invoke<void>("cmd_quit_app"),
  createTempOutput: (prefix: string) =>
    invoke<string>("cmd_create_temp_output", { prefix }),
  copyFile: (from: string, to: string) =>
    invoke<void>("cmd_copy_file", { from, to }),
  inspect: (path: string) => invoke<PdfMetadata>("cmd_inspect_pdf", { path }),
  renderPage: (path: string, page: number, scale: number) =>
    invoke<RenderedPage>("cmd_render_page", { path, page, scale }),
  extractText: (path: string, pages?: string) =>
    invoke<string>("cmd_extract_text", { path, pages: pages ?? null }),
  searchText: (path: string, query: string) =>
    invoke<SearchHit[]>("cmd_search_text", { path, query }),
  merge: (inputs: string[], output: string) =>
    invoke<number>("cmd_merge_pdfs", { inputs, output }),
  split: (input: string, pages: string, output: string) =>
    invoke<number>("cmd_split_pdf", { input, pages, output }),
  saveOrganized: (input: string, transforms: PageTransform[], output: string) =>
    invoke<number>("cmd_save_organized", { input, transforms, output }),
  compress: (input: string, preset: CompressPreset, output: string) =>
    invoke<CompressionReport>("cmd_compress_pdf", { input, preset, output }),
  stampSignature: (
    input: string,
    page: number,
    signaturePngBase64: string,
    rect: NormalizedRect,
    output: string
  ) =>
    invoke<void>("cmd_stamp_signature", {
      input,
      page,
      signaturePngBase64,
      rect,
      output,
    }),
  addText: (
    input: string,
    page: number,
    text: string,
    x: number,
    y: number,
    fontSize: number,
    color: RgbColor,
    output: string
  ) =>
    invoke<void>("cmd_add_text", {
      input,
      page,
      text,
      x,
      y,
      fontSize,
      color,
      output,
    }),
  addHighlight: (
    input: string,
    page: number,
    rect: NormalizedRect,
    color: RgbColor,
    output: string
  ) =>
    invoke<void>("cmd_add_highlight", { input, page, rect, color, output }),
  addRedact: (
    input: string,
    page: number,
    rect: NormalizedRect,
    output: string
  ) => invoke<void>("cmd_add_redact", { input, page, rect, output }),
  addStamp: (
    input: string,
    page: number,
    label: string,
    rect: NormalizedRect,
    color: RgbColor,
    output: string
  ) =>
    invoke<void>("cmd_add_stamp", { input, page, label, rect, color, output }),
  addWatermark: (
    input: string,
    text: string,
    opacity: number,
    fontSize: number,
    output: string
  ) =>
    invoke<number>("cmd_add_watermark", {
      input,
      text,
      opacity,
      fontSize,
      output,
    }),
  protect: (input: string, password: string, output: string) =>
    invoke<void>("cmd_protect_pdf", { input, password, output }),
  unlock: (input: string, password: string, output: string) =>
    invoke<void>("cmd_unlock_pdf", { input, password, output }),
  imagesToPdf: (images: string[], output: string) =>
    invoke<number>("cmd_images_to_pdf", { images, output }),
  exportImages: (
    input: string,
    outputDir: string,
    format: "png" | "jpeg",
    dpi: number,
    pages?: string
  ) =>
    invoke<string[]>("cmd_export_images", {
      input,
      outputDir,
      format,
      dpi,
      pages: pages ?? null,
    }),
  createSample: () => invoke<string>("cmd_create_sample_pdf"),
  addStickyNote: (
    input: string,
    page: number,
    author: string,
    comment: string,
    x: number,
    y: number,
    output: string
  ) =>
    invoke<void>("cmd_add_sticky_note", {
      input,
      page,
      author,
      comment,
      x,
      y,
      output,
    }),
  addFreehandInk: (
    input: string,
    page: number,
    strokes: NormPoint[][],
    strokeWidth: number,
    color: RgbColor,
    output: string
  ) =>
    invoke<void>("cmd_add_freehand_ink", {
      input,
      page,
      strokes,
      strokeWidth,
      color,
      output,
    }),
  cropPages: (input: string, margins: CropMargins, output: string) =>
    invoke<number>("cmd_crop_pages", { input, margins, output }),
  addHeaderFooterBates: (
    input: string,
    config: HeaderFooterConfig,
    output: string
  ) => invoke<number>("cmd_add_header_footer_bates", { input, config, output }),
  sanitizeMetadata: (input: string, output: string) =>
    invoke<number>("cmd_sanitize_metadata", { input, output }),
  comparePdfs: (pathA: string, pathB: string, page: number) =>
    invoke<CompareReport>("cmd_compare_pdfs", { pathA, pathB, page }),
  summarizePdf: (path: string, maxPoints = 5) =>
    invoke<PdfSummary>("cmd_summarize_pdf", { path, maxPoints }),
  createTemplate: (kind: TemplateKind) =>
    invoke<string>("cmd_create_template_pdf", { kind }),
  inspectPageElements: (path: string, page: number) =>
    invoke<PageEditableContent>("cmd_inspect_page_elements", { path, page }),
  editTextBlock: (
    input: string,
    page: number,
    opIndex: number,
    newText: string,
    newFontSize: number | null,
    newXNorm: number | null,
    newYNorm: number | null,
    newColor: RgbColor | null,
    bold: boolean,
    output: string
  ) =>
    invoke<void>("cmd_edit_text_block", {
      input,
      page,
      opIndex,
      newText,
      newFontSize,
      newXNorm,
      newYNorm,
      newColor,
      bold,
      output,
    }),
  exportDocx: (input: string, output: string) =>
    invoke<number>("cmd_export_docx", { input, output }),
  exportMarkdown: (input: string, output: string) =>
    invoke<number>("cmd_export_markdown", { input, output }),
  exportHtml: (input: string, output: string) =>
    invoke<number>("cmd_export_html", { input, output }),
  listBookmarks: (path: string) =>
    invoke<BookmarkItem[]>("cmd_list_bookmarks", { path }),
  listFormFields: (path: string) =>
    invoke<FormFieldInfo[]>("cmd_list_form_fields", { path }),
  fillFormFields: (
    input: string,
    values: Record<string, string>,
    output: string
  ) => invoke<number>("cmd_fill_form_fields", { input, values, output }),
  preflightAudit: (path: string) =>
    invoke<PreflightReport>("cmd_preflight_audit", { path }),
  insertBlankPage: (input: string, afterPage: number, output: string) =>
    invoke<number>("cmd_insert_blank_page", { input, afterPage, output }),
  burstPdf: (input: string, pagesPerChunk: number, outputDir: string) =>
    invoke<string[]>("cmd_burst_pdf", { input, pagesPerChunk, outputDir }),
  insertImageOnPage: (
    input: string,
    page: number,
    imagePath: string,
    rect: NormalizedRect,
    output: string
  ) =>
    invoke<void>("cmd_insert_image_on_page", {
      input,
      page,
      imagePath,
      rect,
      output,
    }),
  findReplaceText: (
    input: string,
    find: string,
    replace: string,
    page: number | null,
    output: string
  ) =>
    invoke<number>("cmd_find_replace_text", {
      input,
      find,
      replace,
      page,
      output,
    }),
  replacePdfImage: (
    input: string,
    page: number,
    xobjectName: string,
    newImagePath: string,
    output: string
  ) =>
    invoke<void>("cmd_replace_pdf_image", {
      input,
      page,
      xobjectName,
      newImagePath,
      output,
    }),
  deletePdfImage: (
    input: string,
    page: number,
    opIndex: number,
    output: string
  ) =>
    invoke<void>("cmd_delete_pdf_image", { input, page, opIndex, output }),
};
