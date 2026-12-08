// Typed client for the platen daemon API (docs/api.md).
import type {
  ColorMode, Corners, ExportJob, ExportRequest, Item, Preset, Project, ProjectSummary, Rotation, ScanJob,
  ScanRequest, Settings, Status,
} from './types';

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

async function req<T>(method: string, path: string, body?: unknown, keepalive = false): Promise<T> {
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      keepalive,
      headers: body !== undefined ? { 'Content-Type': 'application/json' } : undefined,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
  } catch {
    throw new ApiError(0, 'network');
  }
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
    } catch { /* not json */ }
    throw new ApiError(res.status, msg);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export type SettingsPatch = Partial<Omit<Settings, 'presets'>> & { presets?: Partial<Settings['presets']> };

export const api = {
  status: () => req<Status>('GET', '/api/status'),
  saveSettings: (s: SettingsPatch, keepalive = false) => req<Status>('PUT', '/api/settings', s, keepalive),
  setActive: (project: string | null) => req<Status>('PUT', '/api/active', { project }),

  preview: (dpi?: number) => req<ScanJob>('POST', '/api/preview', dpi ? { dpi } : {}),
  scan: (id: string, body: ScanRequest) => req<ScanJob>('POST', `/api/projects/${id}/scan`, body),
  cancel: () => req<void>('POST', '/api/scan/cancel'),

  projects: () => req<ProjectSummary[]>('GET', '/api/projects'),
  project: (id: string) => req<Project>('GET', `/api/projects/${id}`),
  createProject: (name: string, preset?: Preset) =>
    req<Project>('POST', '/api/projects', preset ? { name, preset } : { name }),
  updateProject: (id: string, patch: { name?: string; preset?: Preset; order?: string[] }) =>
    req<Project>('PATCH', `/api/projects/${id}`, patch),
  deleteProject: (id: string) => req<void>('DELETE', `/api/projects/${id}`),

  updateItem: (
    id: string,
    item: string,
    patch: { rotation?: Rotation; corners?: Corners | null; color?: ColorMode | null },
  ) => req<Item>('PATCH', `/api/projects/${id}/items/${item}`, patch),
  reprocess: (id: string, item: string) => req<Item>('POST', `/api/projects/${id}/items/${item}/reprocess`),
  deleteItem: (id: string, item: string) => req<void>('DELETE', `/api/projects/${id}/items/${item}`),

  exportProject: (id: string, body: ExportRequest) =>
    req<{ job: string }>('POST', `/api/projects/${id}/export`, body),
  exportJob: (job: string) => req<ExportJob>('GET', `/api/exports/${job}`),
};

/** Append a query parameter to a URL. */
export function withParam(url: string, k: string, v: string | number): string {
  return `${url}${url.includes('?') ? '&' : '?'}${k}=${v}`;
}

/** Download link for a stored file (`?download=1` makes the daemon send a readable name). */
export function downloadUrl(url: string): string {
  return withParam(url, 'download', 1);
}
