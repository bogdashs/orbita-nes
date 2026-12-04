import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import "./storage.css";

const API_BASE =
  new URLSearchParams(window.location.search).get("api") || "";

const PLATFORM_ORDER = ["nes", "ps4", "pc"];
const PLATFORM_FILTERS = [
  { id: "all", label: "Все" },
  { id: "nes", label: "NES" },
  { id: "ps4", label: "PS4" },
  { id: "pc", label: "PC" },
];

const PLATFORM_LABELS = { nes: "NES", ps4: "PS4", pc: "PC" };
const KIND_LABELS = {
  game: "Игра",
  folder: "Папка",
  repack: "Репак",
  download: "Загрузка",
};

const SORTS = [
  { id: "size", label: "Размер", hint: "Сначала большие" },
  { id: "title", label: "Название", hint: "По алфавиту" },
];

async function request(path, options = {}) {
  const headers = options.body
    ? { "Content-Type": "application/json" }
    : undefined;
  const response = await fetch(`${API_BASE}${path}`, { ...options, headers });
  const text = await response.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!response.ok || data?.ok === false) {
    throw new Error(data?.error || `HTTP ${response.status}`);
  }
  return data;
}

function formatBytes(value) {
  const bytes = Number(value);
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 Б";
  const units = [
    [1024 ** 4, "ТБ"],
    [1024 ** 3, "ГБ"],
    [1024 ** 2, "МБ"],
    [1024, "КБ"],
  ];
  for (const [size, label] of units) {
    if (bytes >= size) {
      const amount = bytes / size;
      const digits = amount >= 100 ? 0 : amount >= 10 ? 1 : 2;
      return `${amount.toFixed(digits)} ${label}`;
    }
  }
  return `${Math.round(bytes)} Б`;
}

function plural(count, one, few, many) {
  const value = Math.abs(Number(count) || 0);
  const mod10 = value % 10;
  const mod100 = value % 100;
  if (mod10 === 1 && mod100 !== 11) return one;
  if ([2, 3, 4].includes(mod10) && ![12, 13, 14].includes(mod100)) {
    return few;
  }
  return many;
}

function pluralize(count, forms) {
  return `${Number(count) || 0} ${plural(count, ...forms)}`;
}

function pluralFiles(value) {
  const count = Number(value) || 0;
  return pluralize(count, ["файл", "файла", "файлов"]);
}

function formatPercent(value) {
  const amount = Number(value);
  if (!Number.isFinite(amount) || amount <= 0) return "0%";
  if (amount < 1) return "<1%";
  if (amount >= 10) return `${Math.round(amount)}%`;
  return `${amount.toFixed(1).replace(".", ",")}%`;
}

function platformLabel(platform) {
  return PLATFORM_LABELS[platform] || String(platform || "?").toUpperCase();
}

function platformClass(platform) {
  return `is-${PLATFORM_ORDER.includes(platform) ? platform : "other"}`;
}

function coverSource(item) {
  if (!item) return null;
  if (window.location.protocol === "file:") {
    return item.cover || null;
  }
  return item.cover_http ? `${API_BASE}${item.cover_http}` : null;
}

function prefersReducedMotion() {
  return (
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
  );
}

function Icon({ name, className = "" }) {
  const props = {
    className: `storage-icon ${className}`.trim(),
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.6,
    strokeLinecap: "round",
    strokeLinejoin: "round",
    "aria-hidden": "true",
    focusable: "false",
  };

  switch (name) {
    case "search":
      return (
        <svg {...props}>
          <circle cx="11" cy="11" r="6.5" />
          <path d="m16 16 4.2 4.2" />
        </svg>
      );
    case "refresh":
      return (
        <svg {...props}>
          <path d="M20 11a8 8 0 1 0-2.3 5.7" />
          <path d="M20 5v6h-6" />
        </svg>
      );
    case "trash":
      return (
        <svg {...props}>
          <path d="M4 7h16" />
          <path d="M9 7V5h6v2" />
          <path d="M6 7l1 13h10l1-13" />
          <path d="M10 11v5" />
          <path d="M14 11v5" />
        </svg>
      );
    case "eject":
      return (
        <svg {...props}>
          <path d="M12 4 5 14h14L12 4Z" />
          <path d="M5 18h14" />
        </svg>
      );
    case "check":
      return (
        <svg {...props}>
          <path d="m5 12.5 4.2 4.2L19 6.8" />
        </svg>
      );
    case "alert":
      return (
        <svg {...props}>
          <path d="M12 4 3 20h18L12 4Z" />
          <path d="M12 10v4" />
          <path d="M12 17.2v.1" />
        </svg>
      );
    case "close":
      return (
        <svg {...props}>
          <path d="m6 6 12 12" />
          <path d="M18 6 6 18" />
        </svg>
      );
    case "chevron":
      return (
        <svg {...props}>
          <path d="m9 5 7 7-7 7" />
        </svg>
      );
    case "drive":
    default:
      return (
        <svg {...props}>
          <rect x="3" y="5" width="18" height="14" rx="3" />
          <path d="M3 13h18" />
          <circle cx="7" cy="16" r="0.9" fill="currentColor" stroke="none" />
          <path d="M16 16h2" />
        </svg>
      );
  }
}

function StorageCover({ item, variant = "card" }) {
  const [failed, setFailed] = useState(false);
  const source = coverSource(item);
  const label = platformLabel(item?.platform);
  const letter = (item?.title || label || "?").trim().charAt(0).toUpperCase();

  useEffect(() => {
    setFailed(false);
  }, [source]);

  return (
    <span
      className={`storage-cover storage-cover--${variant} ${platformClass(
        item?.platform,
      )}`}
    >
      {source && !failed ? (
        <img
          className="storage-cover-image"
          src={source}
          alt=""
          draggable="false"
          loading={variant === "card" ? "lazy" : "eager"}
          onError={() => setFailed(true)}
        />
      ) : (
        <span className="storage-cover-fallback" aria-hidden="true">
          <span className="storage-cover-ring" />
          <span className="storage-cover-letter">{letter}</span>
          <span className="storage-cover-label">{label}</span>
        </span>
      )}
    </span>
  );
}

function cardFlag(item) {
  if (item.incomplete) return { label: "не завершено", tone: "warn" };
  if (item.kind !== "game") {
    return {
      label: KIND_LABELS[item.kind] || item.kind,
      tone: item.kind,
    };
  }
  if (item.manual) return { label: "вручную", tone: "manual" };
  if (!item.installed) return { label: "нет файла", tone: "warn" };
  return null;
}

function ListSkeleton() {
  return (
    <ul className="ps5-list is-skeleton" aria-hidden="true">
      {Array.from({ length: 6 }, (_, index) => (
        <li className="ps5-row is-skeleton" key={index}>
          <span className="ps5-skeleton-cover" />
          <span className="ps5-skeleton-copy">
            <span />
            <span />
          </span>
          <span className="ps5-skeleton-size" />
        </li>
      ))}
    </ul>
  );
}

function EmptyState({ icon, title, text, action }) {
  return (
    <div className="ps5-state">
      <span className="ps5-state-icon">
        <Icon name={icon} />
      </span>
      <h3>{title}</h3>
      <p>{text}</p>
      {action || null}
    </div>
  );
}

export default function StorageTab({ onChanged } = {}) {
  const [items, setItems] = useState([]);
  const [totalBytes, setTotalBytes] = useState(0);
  const [diskTotal, setDiskTotal] = useState(0);
  const [diskFree, setDiskFree] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [query, setQuery] = useState("");
  const [platform, setPlatform] = useState("all");
  const [sort, setSort] = useState("size");
  const [selectedId, setSelectedId] = useState(null);
  const [confirmId, setConfirmId] = useState(null);
  const [removeError, setRemoveError] = useState("");
  const [busy, setBusy] = useState(null);

  const rowRefs = useRef(new Map());
  const searchRef = useRef(null);
  const dialogRef = useRef(null);
  const deleteLock = useRef(false);
  const focusAfterNav = useRef(false);
  const lastFocus = useRef(null);

  const load = useCallback(async (signal) => {
    setLoading(true);
    setError("");
    try {
      const data = await request("/api/storage", { signal });
      const nextItems = Array.isArray(data?.items) ? data.items : [];
      setItems(nextItems);
      setTotalBytes(
        Number(data?.total_bytes) ||
          nextItems.reduce(
            (sum, item) => sum + (Number(item.size_bytes) || 0),
            0,
          ),
      );
      setDiskTotal(Number(data?.disk_total_bytes) || 0);
      setDiskFree(Number(data?.disk_free_bytes) || 0);
    } catch (loadError) {
      if (loadError.name !== "AbortError") {
        setError(loadError.message || "Не удалось прочитать хранилище.");
      }
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    load(controller.signal);
    return () => controller.abort();
  }, [load]);

  useEffect(() => {
    if (!notice) return undefined;
    const timer = window.setTimeout(() => setNotice(""), 8000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const counts = useMemo(() => {
    const result = { all: items.length };
    for (const item of items) {
      result[item.platform] = (result[item.platform] || 0) + 1;
    }
    return result;
  }, [items]);

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const list = items.filter((item) => {
      if (platform !== "all" && item.platform !== platform) return false;
      if (!needle) return true;
      return `${item.title || ""}\n${item.path || ""}\n${item.root || ""}`
        .toLowerCase()
        .includes(needle);
    });
    list.sort((left, right) => {
      if (sort === "title") {
        const byTitle = (left.title || "").localeCompare(
          right.title || "",
          "ru",
        );
        if (byTitle !== 0) return byTitle;
      }
      const bySize =
        (Number(right.size_bytes) || 0) - (Number(left.size_bytes) || 0);
      if (bySize !== 0) return bySize;
      return (left.title || "").localeCompare(right.title || "", "ru");
    });
    return list;
  }, [items, platform, query, sort]);

  const visibleBytes = useMemo(
    () =>
      visible.reduce(
        (sum, item) => sum + (Number(item.size_bytes) || 0),
        0,
      ),
    [visible],
  );

  const usage = useMemo(() => {
    let games = 0;
    let repacks = 0;
    let other = 0;
    for (const item of items) {
      const bytes = Number(item.size_bytes) || 0;
      if (item.kind === "game") games += bytes;
      else if (item.kind === "repack" || item.kind === "download") {
        repacks += bytes;
      } else {
        other += bytes;
      }
    }
    const libraryTotal = games + repacks + other;
    const diskUsed =
      diskTotal > 0 ? Math.max(0, diskTotal - diskFree) : libraryTotal;
    const libraryUsed =
      diskTotal > 0 ? Math.min(libraryTotal, diskUsed) : libraryTotal;
    const scale = libraryTotal > 0 ? libraryUsed / libraryTotal : 0;
    const otherDisk = diskTotal > 0 ? Math.max(0, diskUsed - libraryUsed) : 0;
    const free = diskTotal > 0 ? Math.max(0, diskTotal - diskUsed) : 0;
    const denominator = diskTotal > 0 ? diskTotal : Math.max(libraryTotal, 1);
    const rows = [
      {
        id: "games",
        label: "Игры и приложения",
        bytes: games * scale,
        color: "#5b8cff",
      },
      {
        id: "repacks",
        label: "Репаки и загрузки",
        bytes: repacks * scale,
        color: "#6ed4a4",
      },
      {
        id: "other",
        label: "Другое",
        bytes: other * scale + otherDisk,
        color: "#7f8a9d",
      },
    ];
    if (diskTotal > 0) {
      rows.push({
        id: "free",
        label: "Свободно",
        bytes: free,
        color: "rgba(255, 255, 255, 0.12)",
      });
    }
    return {
      rows: rows.map((row) => ({
        ...row,
        percent: denominator > 0 ? (row.bytes / denominator) * 100 : 0,
      })),
      denominator,
      diskUsed,
      free,
      libraryTotal,
    };
  }, [items, diskTotal, diskFree]);

  const selected =
    visible.find((item) => item.id === selectedId) || visible[0] || null;
  const confirmItem = confirmId
    ? items.find((item) => item.id === confirmId) || null
    : null;
  const dialogOpen = Boolean(confirmItem);

  useEffect(() => {
    if (!visible.length) {
      setSelectedId(null);
      return;
    }
    setSelectedId((current) =>
      current && visible.some((item) => item.id === current)
        ? current
        : visible[0].id,
    );
  }, [visible]);

  useEffect(() => {
    if (!selectedId) return;
    const node = rowRefs.current.get(selectedId);
    if (!node) return;
    node.scrollIntoView({
      block: "nearest",
      behavior: prefersReducedMotion() ? "auto" : "smooth",
    });
    if (focusAfterNav.current) {
      focusAfterNav.current = false;
      node.focus({ preventScroll: true });
    }
  }, [selectedId]);

  const moveSelection = useCallback(
    (delta) => {
      if (!visible.length) return;
      focusAfterNav.current = true;
      setSelectedId((current) => {
        const index = visible.findIndex((item) => item.id === current);
        if (index === -1) return visible[0].id;
        const next = Math.min(
          Math.max(index + delta, 0),
          visible.length - 1,
        );
        if (visible[next].id === current) {
          focusAfterNav.current = false;
          return current;
        }
        return visible[next].id;
      });
    },
    [visible],
  );

  const openConfirm = useCallback((item) => {
    if (!item || deleteLock.current) return;
    lastFocus.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    setRemoveError("");
    setConfirmId(item.id);
  }, []);

  const closeConfirm = useCallback(() => {
    if (deleteLock.current) return;
    setConfirmId(null);
    setRemoveError("");
  }, []);

  const removeItem = async (item, deleteFiles) => {
    if (!item || deleteLock.current) return;
    deleteLock.current = true;
    setBusy({ id: item.id, deleteFiles });
    setRemoveError("");
    setError("");
    try {
      const result = await request("/api/storage/delete", {
        method: "POST",
        body: JSON.stringify({ id: item.id, delete_files: deleteFiles }),
      });
      const freedRaw = Number(result?.freed_bytes);
      const freed = Number.isFinite(freedRaw)
        ? freedRaw
        : deleteFiles
          ? Number(item.size_bytes) || 0
          : 0;
      const title = item.title || "Элемент";
      const message = deleteFiles
        ? freed > 0
          ? `«${title}» удалено с диска. Освобождено ${formatBytes(freed)}.`
          : `«${title}» удалено с диска.`
        : `«${title}» убрано из библиотеки — файлы остались на диске.`;

      setConfirmId(null);
      focusAfterNav.current = true;
      await load();
      setNotice(message);
      onChanged?.();
    } catch (removeFailure) {
      setRemoveError(
        removeFailure.message || "Не удалось выполнить действие.",
      );
    } finally {
      deleteLock.current = false;
      setBusy(null);
    }
  };

  useEffect(() => {
    if (dialogOpen) return undefined;
    const onKey = (event) => {
      if (event.defaultPrevented) return;
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      const target = event.target;
      if (target instanceof HTMLElement) {
        const tag = target.tagName;
        if (
          tag === "INPUT" ||
          tag === "TEXTAREA" ||
          tag === "SELECT" ||
          target.isContentEditable
        ) {
          if (event.key === "Escape" && tag === "INPUT") {
            setQuery("");
            target.blur();
          }
          return;
        }
      }
      if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
        event.preventDefault();
        moveSelection(-1);
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowRight") {
        event.preventDefault();
        moveSelection(1);
        return;
      }
      if (event.key === "/") {
        event.preventDefault();
        searchRef.current?.focus();
        return;
      }
      if (event.key === "Enter" && !event.repeat && selected) {
        event.preventDefault();
        openConfirm(selected);
        return;
      }
      if (event.key === "Escape" && query) {
        event.preventDefault();
        setQuery("");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dialogOpen, moveSelection, openConfirm, selected, query]);

  useEffect(() => {
    if (!dialogOpen) return undefined;
    const timer = window.setTimeout(() => {
      const node = dialogRef.current;
      if (!node) return;
      const target =
        node.querySelector("[data-autofocus]") ||
        node.querySelector("button:not(:disabled)");
      target?.focus();
    }, 40);
    return () => {
      window.clearTimeout(timer);
      const previous = lastFocus.current;
      lastFocus.current = null;
      if (previous && document.contains(previous)) {
        previous.focus({ preventScroll: true });
      }
    };
  }, [dialogOpen, confirmId]);

  useEffect(() => {
    if (!dialogOpen) return undefined;
    const onKey = (event) => {
      if (event.key === "Escape" || event.key === "Backspace") {
        event.preventDefault();
        event.stopPropagation();
        if (!deleteLock.current) closeConfirm();
        return;
      }
      if (event.key === "Tab") {
        const node = dialogRef.current;
        if (!node) return;
        const buttons = Array.from(
          node.querySelectorAll("button:not(:disabled)"),
        );
        if (!buttons.length) return;
        event.preventDefault();
        event.stopPropagation();
        const currentIndex = buttons.indexOf(document.activeElement);
        const delta = event.shiftKey ? -1 : 1;
        const nextIndex =
          currentIndex === -1
            ? 0
            : (currentIndex + delta + buttons.length) % buttons.length;
        buttons[nextIndex].focus();
        return;
      }
      if (
        event.key === "ArrowLeft" ||
        event.key === "ArrowUp" ||
        event.key === "ArrowRight" ||
        event.key === "ArrowDown"
      ) {
        const node = dialogRef.current;
        if (!node) return;
        const buttons = Array.from(
          node.querySelectorAll("button:not(:disabled)"),
        );
        if (!buttons.length) return;
        event.preventDefault();
        event.stopPropagation();
        const currentIndex = buttons.indexOf(document.activeElement);
        const delta =
          event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 1;
        const nextIndex =
          currentIndex === -1
            ? 0
            : (currentIndex + delta + buttons.length) % buttons.length;
        buttons[nextIndex].focus();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [dialogOpen, closeConfirm]);

  const usageLabel = usage.rows.length
    ? usage.rows
        .map(
          (row) =>
            `${row.label} — ${formatBytes(row.bytes)}, ${formatPercent(
              row.percent,
            )}`,
        )
        .join("; ")
    : "нет данных";

  const selectedIsMissing =
    selected?.kind === "game" && !selected.installed;
  const title =
    platform === "all"
      ? "Игры и приложения"
      : `${platformLabel(platform)} · содержимое`;

  return (
    <section
      className="storage-pane ps5-storage"
      aria-labelledby="storage-title"
      aria-busy={loading || Boolean(busy)}
    >
      <div className="storage-stage" aria-hidden="true">
        <span className="storage-stage-glow" />
      </div>

      <header className="ps5-header">
        <div className="ps5-header-copy">
          <span className="ps5-kicker">Настройки · Накопитель</span>
          <h1 id="storage-title">Хранилище</h1>
          {loading && !items.length ? (
            <p className="ps5-sub is-loading">
              <span className="storage-spinner" aria-hidden="true" />
              Сканируем папки библиотеки…
            </p>
          ) : (
            <p className="ps5-sub">
              <strong>{formatBytes(totalBytes)}</strong>
              <span>занято библиотекой</span>
              <i aria-hidden="true" />
              <span>
                {pluralize(items.length, [
                  "элемент",
                  "элемента",
                  "элементов",
                ])}
              </span>
            </p>
          )}
        </div>
        <div className="ps5-header-actions">
          <span className="ps5-free-space">
            <small>Свободно</small>
            <strong>
              {diskTotal > 0 ? formatBytes(diskFree) : "—"}
            </strong>
          </span>
          <button
            type="button"
            className="ps5-refresh"
            onClick={() => load()}
            disabled={loading || Boolean(busy)}
            aria-label="Пересканировать папки библиотеки"
            title="Пересканировать папки библиотеки"
          >
            {loading ? (
              <span className="storage-spinner" aria-hidden="true" />
            ) : (
              <Icon name="refresh" />
            )}
            <span>{loading ? "Сканируем" : "Обновить"}</span>
          </button>
        </div>
      </header>

      <section className="ps5-capacity" aria-label="Использование накопителя">
        <div className="ps5-capacity-head">
          <span className="ps5-capacity-label">
            <Icon name="drive" />
            Использование накопителя
          </span>
          <span className="ps5-capacity-total">
            {diskTotal > 0
              ? `${formatBytes(usage.diskUsed)} из ${formatBytes(diskTotal)}`
              : `${formatBytes(totalBytes)} в библиотеке`}
          </span>
        </div>
        <div
          className={`ps5-bar${
            loading && !items.length ? " is-loading" : ""
          }`}
          role="img"
          aria-label={`Занято ${formatBytes(
            usage.diskUsed,
          )}. ${usageLabel}`}
        >
          {loading && !items.length ? (
            <span className="ps5-bar-seg is-empty" />
          ) : usage.rows.every((row) => row.bytes <= 0) ? (
            <span className="ps5-bar-seg is-empty" />
          ) : (
            usage.rows
              .filter((row) => row.bytes > 0)
              .map((row) => (
                <span
                  key={row.id}
                  className={`ps5-bar-seg is-${row.id}`}
                  style={{
                    flexGrow: Math.max(row.bytes, 0.001),
                    background: row.id === "free" ? undefined : row.color,
                  }}
                  title={`${row.label}: ${formatBytes(
                    row.bytes,
                  )} (${formatPercent(row.percent)})`}
                />
              ))
          )}
        </div>
        <div className="ps5-legend">
          {usage.rows.map((row) => (
            <span className="ps5-legend-item" key={row.id}>
              <i
                className={`ps5-legend-dot is-${row.id}`}
                style={row.id === "free" ? undefined : { background: row.color }}
                aria-hidden="true"
              />
              <span>{row.label}</span>
              <strong>{formatBytes(row.bytes)}</strong>
              {diskTotal > 0 ? (
                <em>{formatPercent(row.percent)}</em>
              ) : null}
            </span>
          ))}
        </div>
      </section>

      <section className="ps5-content" aria-label={title}>
        <div className="ps5-content-head">
          <div>
            <span className="ps5-section-kicker">Содержимое</span>
            <h2>{title}</h2>
          </div>
          <span className="ps5-content-meta">
            {pluralize(visible.length, [
              "элемент",
              "элемента",
              "элементов",
            ])}{" "}
            · {formatBytes(visibleBytes)}
          </span>
        </div>

        <div className="ps5-toolbar">
          <div
            className="ps5-tabs"
            role="group"
            aria-label="Фильтр по платформе"
          >
            {PLATFORM_FILTERS.map((entry) => (
              <button
                key={entry.id}
                type="button"
                className={`ps5-tab${
                  platform === entry.id ? " is-active" : ""
                }`}
                aria-pressed={platform === entry.id}
                disabled={loading && !items.length}
                onClick={() => setPlatform(entry.id)}
              >
                <span>{entry.label}</span>
                <span className="ps5-tab-count">
                  {counts[entry.id] || 0}
                </span>
              </button>
            ))}
          </div>

          <div className="ps5-tools">
            <label className="ps5-search" htmlFor="storage-search">
              <Icon name="search" />
              <input
                id="storage-search"
                ref={searchRef}
                type="search"
                value={query}
                autoComplete="off"
                spellCheck="false"
                placeholder="Поиск"
                disabled={loading && !items.length}
                onChange={(event) => setQuery(event.target.value)}
              />
              {query ? (
                <button
                  type="button"
                  className="ps5-search-clear"
                  aria-label="Очистить поиск"
                  onClick={() => setQuery("")}
                >
                  <Icon name="close" />
                </button>
              ) : null}
            </label>

            <div
              className="ps5-sort"
              role="group"
              aria-label="Сортировка списка"
            >
              {SORTS.map((entry) => (
                <button
                  key={entry.id}
                  type="button"
                  className={sort === entry.id ? "is-active" : ""}
                  aria-pressed={sort === entry.id}
                  title={entry.hint}
                  disabled={loading && !items.length}
                  onClick={() => setSort(entry.id)}
                >
                  {entry.label}
                </button>
              ))}
            </div>
          </div>
        </div>

        {error && items.length ? (
          <div className="ps5-alert" role="alert">
            <Icon name="alert" />
            <span>{error}</span>
            <button
              type="button"
              aria-label="Скрыть сообщение об ошибке"
              onClick={() => setError("")}
            >
              <Icon name="close" />
            </button>
          </div>
        ) : null}

        <div className="ps5-list-wrap">
          {loading && !items.length ? (
            <ListSkeleton />
          ) : error && !items.length ? (
            <EmptyState
              icon="alert"
              title="Не удалось прочитать хранилище"
              text={error}
              action={
                <button
                  type="button"
                  className="ps5-state-button"
                  onClick={() => load()}
                >
                  Повторить
                </button>
              }
            />
          ) : !items.length ? (
            <EmptyState
              icon="drive"
              title="Хранилище пусто"
              text="Orbita не нашла игры в папках библиотеки. Добавьте файлы в roms/, games/pc или games/ps4 — они появятся здесь."
            />
          ) : !visible.length ? (
            <EmptyState
              icon="search"
              title="Ничего не найдено"
              text="Измените запрос или сбросьте фильтр платформы."
              action={
                <button
                  type="button"
                  className="ps5-state-button"
                  onClick={() => {
                    setQuery("");
                    setPlatform("all");
                  }}
                >
                  Сбросить фильтры
                </button>
              }
            />
          ) : (
            <ul
              className="ps5-list"
              role="listbox"
              aria-label={title}
            >
              {visible.map((item) => {
                const active = selected?.id === item.id;
                const flag = cardFlag(item);
                return (
                  <li key={item.id}>
                    <button
                      type="button"
                      role="option"
                      aria-selected={active}
                      className={`ps5-row${active ? " is-selected" : ""}`}
                      ref={(node) => {
                        if (node) rowRefs.current.set(item.id, node);
                        else rowRefs.current.delete(item.id);
                      }}
                      onClick={() => setSelectedId(item.id)}
                      onDoubleClick={() => openConfirm(item)}
                    >
                      <span className="ps5-row-cover">
                        <StorageCover item={item} variant="row" />
                      </span>
                      <span className="ps5-row-copy">
                        <span className="ps5-row-titleline">
                          <span className="ps5-row-title">
                            {item.title || "Без названия"}
                          </span>
                          {flag ? (
                            <span
                              className={`ps5-flag is-${flag.tone}`}
                            >
                              {flag.label}
                            </span>
                          ) : null}
                        </span>
                        <span className="ps5-row-meta">
                          <span>{platformLabel(item.platform)}</span>
                          <i aria-hidden="true" />
                          <span>
                            {KIND_LABELS[item.kind] || "Элемент"}
                          </span>
                          <i aria-hidden="true" />
                          <span>{pluralFiles(item.file_count)}</span>
                        </span>
                      </span>
                      <span className="ps5-row-size">
                        {formatBytes(item.size_bytes)}
                      </span>
                      <span className="ps5-row-chevron" aria-hidden="true">
                        <Icon name="chevron" />
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </section>

      <footer className="ps5-footer">
        {selected ? (
          <div className="ps5-selection">
            <div className="ps5-selection-main">
              <span className="ps5-selection-label">Выбрано</span>
              <strong>{selected.title || "Без названия"}</strong>
              <span className="ps5-selection-meta">
                {platformLabel(selected.platform)} ·{" "}
                {formatBytes(selected.size_bytes)} ·{" "}
                {pluralFiles(selected.file_count)}
                {selectedIsMissing ? " · файл не найден" : ""}
              </span>
              <code title={selected.path}>{selected.path}</code>
            </div>
            <div className="ps5-selection-actions">
              {selected.manual ? (
                <button
                  type="button"
                  className="ps5-action"
                  disabled={Boolean(busy)}
                  onClick={() => openConfirm(selected)}
                >
                  <Icon name="eject" />
                  Убрать из библиотеки
                </button>
              ) : null}
              <button
                type="button"
                className="ps5-action is-danger"
                disabled={Boolean(busy)}
                onClick={() => openConfirm(selected)}
              >
                <Icon name="trash" />
                Удалить с диска
              </button>
            </div>
          </div>
        ) : (
          <span className="ps5-selection-empty">
            Выберите игру, чтобы увидеть размер и действия.
          </span>
        )}
        <div className="ps5-keyhints" aria-hidden="true">
          <span>
            <kbd className="storage-kbd">↑</kbd>
            <kbd className="storage-kbd">↓</kbd>
            выбор
          </span>
          <span>
            <kbd className="storage-kbd">Enter</kbd>
            действия
          </span>
          <span>
            <kbd className="storage-kbd">/</kbd>
            поиск
          </span>
        </div>
      </footer>

      {dialogOpen
        ? createPortal(
            <div
              className="storage-dialog-scrim"
              onMouseDown={(event) => {
                if (event.target === event.currentTarget) closeConfirm();
              }}
            >
              <div
                className="storage-dialog"
                role="dialog"
                aria-modal="true"
                aria-labelledby="storage-dialog-title"
                aria-describedby="storage-dialog-desc"
                aria-busy={Boolean(busy)}
                ref={dialogRef}
              >
                <div className="storage-dialog-head">
                  <span className="storage-dialog-icon">
                    <Icon name={confirmItem.manual ? "eject" : "trash"} />
                  </span>
                  <div className="storage-dialog-head-copy">
                    <span className="storage-dialog-kicker">
                      Управление хранилищем
                    </span>
                    <h2 id="storage-dialog-title">
                      {confirmItem.manual
                        ? "Что сделать с элементом?"
                        : "Удалить с диска?"}
                    </h2>
                  </div>
                  <button
                    type="button"
                    className="storage-dialog-close"
                    aria-label="Закрыть окно"
                    onClick={closeConfirm}
                    disabled={Boolean(busy)}
                  >
                    <Icon name="close" />
                  </button>
                </div>

                <p className="storage-dialog-desc" id="storage-dialog-desc">
                  {confirmItem.manual
                    ? "Элемент добавлен вручную. Можно убрать только запись из библиотеки, сохранив файлы, или удалить папку с диска навсегда."
                    : "Файлы этого элемента будут удалены с диска. Это действие нельзя отменить."}
                </p>

                <div className="storage-dialog-item">
                  <StorageCover item={confirmItem} variant="mini" />
                  <span className="storage-dialog-item-copy">
                    <span className="storage-dialog-item-title">
                      {confirmItem.title || "Без названия"}
                    </span>
                    <span className="storage-dialog-item-meta">
                      {platformLabel(confirmItem.platform)} ·{" "}
                      {KIND_LABELS[confirmItem.kind] || "Элемент"} ·{" "}
                      {pluralFiles(confirmItem.file_count)}
                    </span>
                  </span>
                  <strong>{formatBytes(confirmItem.size_bytes)}</strong>
                </div>

                <div className="storage-dialog-choices">
                  {confirmItem.manual ? (
                    <button
                      type="button"
                      className="storage-choice"
                      data-autofocus="true"
                      disabled={Boolean(busy)}
                      onClick={() => removeItem(confirmItem, false)}
                    >
                      <span className="storage-choice-icon">
                        <Icon name="eject" />
                      </span>
                      <span className="storage-choice-copy">
                        <strong>Убрать из библиотеки</strong>
                        <small>Файлы останутся на диске</small>
                      </span>
                      {busy?.deleteFiles === false ? (
                        <span className="storage-spinner" aria-hidden="true" />
                      ) : (
                        <Icon
                          name="chevron"
                          className="storage-choice-arrow"
                        />
                      )}
                    </button>
                  ) : null}

                  <button
                    type="button"
                    className="storage-choice is-danger"
                    disabled={Boolean(busy)}
                    onClick={() => removeItem(confirmItem, true)}
                  >
                    <span className="storage-choice-icon">
                      <Icon name="trash" />
                    </span>
                    <span className="storage-choice-copy">
                      <strong>Удалить с диска</strong>
                      <small>
                        {confirmItem.manual
                          ? "Удалить файлы без возможности восстановления"
                          : "Файлы будут удалены безвозвратно"}
                      </small>
                    </span>
                    {busy?.deleteFiles === true ? (
                      <span className="storage-spinner" aria-hidden="true" />
                    ) : (
                      <Icon
                        name="chevron"
                        className="storage-choice-arrow"
                      />
                    )}
                  </button>
                </div>

                {removeError ? (
                  <p className="storage-dialog-error" role="alert">
                    <Icon name="alert" />
                    {removeError}
                  </p>
                ) : null}

                <button
                  type="button"
                  className="storage-dialog-cancel"
                  data-autofocus={confirmItem.manual ? undefined : "true"}
                  onClick={closeConfirm}
                  disabled={Boolean(busy)}
                >
                  Отмена
                </button>

                <div className="storage-dialog-hint">
                  <span>
                    {confirmItem.manual
                      ? "Убрать запись можно без удаления файлов."
                      : "Восстановить удалённые файлы не получится."}
                  </span>
                  <span>
                    <kbd className="storage-kbd">Esc</kbd> закрыть
                  </span>
                </div>
              </div>
            </div>,
            document.body,
          )
        : null}

      {notice ? (
        <div className="storage-toast" role="status">
          <span className="storage-toast-icon" aria-hidden="true">
            <Icon name="check" />
          </span>
          <span className="storage-toast-text">{notice}</span>
          <button
            type="button"
            className="storage-toast-close"
            aria-label="Скрыть уведомление"
            onClick={() => setNotice("")}
          >
            <Icon name="close" />
          </button>
        </div>
      ) : null}
    </section>
  );
}
