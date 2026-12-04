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
  games: (offset = 0, limit = 80) =>
    request(`/api/games?offset=${offset}&limit=${limit}`),
  store: () => request("/api/store"),
  state: () => request("/api/state"),
  settings: () => request("/api/settings"),
  saveSettings: (settings) =>
    request("/api/settings", {
      method: "POST",
      body: JSON.stringify(settings),
    }),
  launch: (game) =>
    request("/api/launch", {
      method: "POST",
      body: JSON.stringify({
        id: game?.id,
        file: game?.file,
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
