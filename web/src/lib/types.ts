// Types mirroring docs/api.md. Keep in sync with the daemon.

export type ColorMode = 'color' | 'gray' | 'bw' | 'original';
export type Preset = 'photos' | 'document' | 'raw';
export type ButtonAction = Preset | 'preview' | 'none';
export type Point = [number, number];
/** 4 points clockwise from the item's top-left, fractions 0..1 (scanner coordinates). */
export type Corners = [Point, Point, Point, Point];
/** [x0, y0, x1, y1], fractions of the bed (scanner coordinates). */
export type Area = [number, number, number, number];

export interface PresetDefaults {
  dpi: number;
  color: ColorMode;
}

export interface Settings {
  orientation: 0 | 180;
  auto_preview: boolean;
  presets: Record<Preset, PresetDefaults>;
  /** hardware button number ("1", "2", …) -> action */
  buttons: Record<string, ButtonAction>;
}

export interface ScannerStatus {
  connected: boolean;
  busy: boolean;
  id: string | null;
  vendor: string | null;
  model: string | null;
  kind: string | null;
  resolutions: number[];
  modes: string[];
  bed_mm: [number, number];
  /** number of hardware buttons (0 = none) */
  buttons: number;
  /** button number ("1", …) -> name printed on the device, when known ({} otherwise) */
  button_labels?: Record<string, string>;
  /** when not connected: why ("no scanner found", "SANE is not installed …") */
  message?: string | null;
  sane_version?: string | null;
}

export interface WorkerStatus {
  available: boolean;
  ocr: boolean;
  ocr_languages: string[];
}

export interface Status {
  version: string;
  scanner: ScannerStatus;
  worker: WorkerStatus;
  active_project: string | null;
  storage?: { path: string; free_bytes: number | null; volatile: boolean };
  settings: Settings;
  /** the running preview/scan, null when idle (restores the scan display after a reload) */
  job?: ScanJob | null;
}

export type RegionKind = 'photo' | 'document';

export interface Region {
  kind: RegionKind;
  corners: Corners;
  angle?: number;
  confidence?: number;
}

export type Layout = 'photos' | 'document' | 'empty' | 'mixed';

export interface PreviewInfo {
  image: string;
  width: number;
  height: number;
  dpi: number;
  orientation: number;
  regions: Region[];
  layout: Layout;
}

export type ItemKind = 'photo' | 'document' | 'raw';
export type Rotation = 0 | 90 | 180 | 270;

export interface Item {
  id: string;
  shot: string;
  kind: ItemKind;
  created: string;
  state: 'processing' | 'ready' | 'error';
  error: string | null;
  corners: Corners | null;
  /** what the worker found itself when `corners` is null (documents) */
  detected_corners?: Corners | null;
  rotation: Rotation;
  color: ColorMode | null;
  dpi: number;
  width: number;
  height: number;
  warnings: string[];
  rev: number;
  image: string | null;
  thumb: string | null;
  raw: string;
}

export interface ProjectSummary {
  id: string;
  name: string;
  created: string;
  updated: string;
  preset: Preset;
  item_count: number;
  cover: string | null;
}

export interface Project {
  id: string;
  name: string;
  created: string;
  updated: string;
  preset: Preset;
  items: Item[];
}

export interface ScanJob {
  job: string;
  kind: 'preview' | 'scan';
  project: string | null;
  state: 'scanning' | 'processing' | 'done' | 'error' | 'cancelled';
  progress: number;
  dpi: number;
  area: Area;
  live: string | null;
  shot: string | null;
  error: string | null;
}

export interface ScanRequest {
  preset?: Preset;
  dpi?: number;
  color?: ColorMode;
  regions?: Region[];
  area?: Area;
}

export interface ExportJob {
  job: string;
  project: string;
  state: 'running' | 'done' | 'error';
  progress: number;
  download: string | null;
  error: string | null;
}

export interface ExportRequest {
  format: 'pdf' | 'zip';
  ocr?: boolean;
  languages?: string[];
  items?: string[];
  raw?: boolean;
}

export interface EventMap {
  status: Status;
  job: ScanJob;
  preview: PreviewInfo;
  project: ProjectSummary;
  project_deleted: { id: string };
  item: { project: string; item: Item; index: number };
  item_updated: { project: string; item: Item };
  item_deleted: { project: string; item: string };
  button: { button: number; action: ButtonAction };
  export: ExportJob;
  error: { message: string };
}
