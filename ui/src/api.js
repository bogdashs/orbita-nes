const API_BASE =
  new URLSearchParams(window.location.search).get("api") || "";

async function request(path, options = {}) {
  const headers = options.body
    ? { "Content-Type": "application/json" }
    : undefined;
  const response = await fetch(`${API_BASE}${path}`, {
    ...options,
    headers,
  });
  const text = await response.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!response.ok) {
    throw new Error(data?.error || `HTTP ${response.status}`);
  }
  return data;
}

export const api = {
  games: (offset = 0, limit = 60, platform = "all") =>
    request(
      `/api/games?offset=${offset}&limit=${limit}${
        platform && platform !== "all" ? `&platform=${platform}` : ""
      }`,
    ),
  store: (offset = 0, limit = 60) =>
    request(`/api/store?offset=${offset}&limit=${limit}`),
  searchCatalog: (query, limit = 30, platform = "all") =>
    request(
      `/api/catalog/search?q=${encodeURIComponent(query)}&limit=${limit}${
        platform && platform !== "all" ? `&platform=${platform}` : ""
      }`,
    ),
  state: () => request("/api/state"),
  settings: () => request("/api/settings"),
  saveSettings: (settings) =>
    request("/api/settings", {
      method: "POST",
      body: JSON.stringify(settings),
    }),
  runners: () => request("/api/runners"),
  saveRunners: (runners) =>
    request("/api/runners", {
      method: "POST",
      body: JSON.stringify({ runners }),
    }),
  sources: () => request("/api/sources"),
  addSource: (url) =>
    request("/api/sources/add", {
      method: "POST",
      body: JSON.stringify({ url }),
    }),
  toggleSource: (id, enabled) =>
    request("/api/sources/toggle", {
      method: "POST",
      body: JSON.stringify({ id, enabled }),
    }),
  refreshSource: (id) =>
    request("/api/sources/refresh", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  removeSource: (id) =>
    request("/api/sources/remove", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  addLegalSource: () =>
    request("/api/sources/add-legal", {
      method: "POST",
      body: "{}",
    }),
  startSourceDownload: (id) =>
    request("/api/sources/download", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  cancelSourceDownload: (id) =>
    request("/api/sources/cancel", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  sourceDownloads: () => request("/api/sources/downloads"),
  addGame: (game) =>
    request("/api/library/add", {
      method: "POST",
      body: JSON.stringify(game),
    }),
  removeGame: (id) =>
    request("/api/library/remove", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  launch: (game) =>
    request("/api/launch", {
      method: "POST",
      body: JSON.stringify({
        id: game?.id,
        file: game?.file,
        platform: game?.platform,
      }),
    }),
  download: (id) =>
    request("/api/store/download", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  requestCover: (id) =>
    request("/api/cover/request", {
      method: "POST",
      body: JSON.stringify({ id }),
    }),
  refresh: () => request("/api/refresh", { method: "POST", body: "{}" }),
  quit: () => {
    fetch(`${API_BASE}/api/quit`, {
      method: "POST",
      body: "{}",
      keepalive: true,
    }).catch(() => {});
  },
};

export const IS_FILE_PAGE = window.location.protocol === "file:";

export function coverFor(item) {
  if (!item) return null;
  return IS_FILE_PAGE ? item.cover : item.cover_http || item.cover;
}

export function backgroundFor(item) {
  if (!item) return null;
  if (IS_FILE_PAGE) return item.background || item.cover;
  return item.background_http || item.background || item.cover_http || item.cover;
}
