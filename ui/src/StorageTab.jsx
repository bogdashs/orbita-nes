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

function RailSkeleton() {
  return (
    <div className="storage-skeleton-row" aria-hidden="true">
      {Array.from({ length: 5 }, (_, index) => (
        <div className="storage-skeleton-card" key={index}>
          <span className="storage-skeleton-cover" />
          <span className="storage-skeleton-line is-title" />
          <span className="storage-skeleton-line is-sub" />
        </div>
      ))}
    </div>
  );
}

function DetailSkeleton() {
  return (
    <div className="storage-detail-skeleton" aria-hidden="true">
      <span className="storage-skeleton-hero" />
      <span className="storage-skeleton-line is-kicker" />
      <span className="storage-skeleton-line is-title" />
      <span className="storage-skeleton-line" />
      <span className="storage-skeleton-line is-short" />
      <span className="storage-skeleton-block" />
    </div>
  );
}

export default function StorageTab({ onChanged } = {}) {
  const [items, setItems] = useState([]);
  const [totalBytes, setTotalBytes] = useState(0);
  const [roots, setRoots] = useState([]);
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

  const railRef = useRef(null);
  const cardRefs = useRef(new Map());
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
      setRoots(Array.isArray(data?.roots) ? data.roots : []);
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

  const kindCounts = useMemo(() => {
    const result = { game: 0, repack: 0, download: 0, folder: 0 };
    for (const item of items) {
      if (item.kind === "game") result.game += 1;
      else if (item.kind === "repack") result.repack += 1;
      else if (item.kind === "download") result.download += 1;
      else if (item.kind === "folder") result.folder += 1;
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
    const map = new Map();
    const total = Number(totalBytes) || 0;
    for (const item of items) {
      const id = PLATFORM_ORDER.includes(item.platform)
        ? item.platform
        : "other";
      const entry = map.get(id) || {
        id,
        label: id === "other" ? "Другое" : platformLabel(id),
        bytes: 0,
        count: 0,
      };
      entry.bytes += Number(item.size_bytes) || 0;
      entry.count += 1;
      map.set(id, entry);
    }
    return [...PLATFORM_ORDER, "other"]
      .map((id) => map.get(id))
      .filter(Boolean)
      .map((entry) => ({
        ...entry,
        percent: total > 0 ? (entry.bytes / total) * 100 : 0,
      }));
  }, [items, totalBytes]);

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
    const node = cardRefs.current.get(selectedId);
    const rail = railRef.current;
    if (!node || !rail) return;
    const nodeRect = node.getBoundingClientRect();
    const railRect = rail.getBoundingClientRect();
    const padding = 20;
    if (nodeRect.left < railRect.left + padding) {
      rail.scrollBy({
        left: nodeRect.left - railRect.left - padding,
        behavior: prefersReducedMotion() ? "auto" : "smooth",
      });
    } else if (nodeRect.right > railRect.right - padding) {
      rail.scrollBy({
        left: nodeRect.right - railRect.right + padding,
        behavior: prefersReducedMotion() ? "auto" : "smooth",
      });
    }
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
          return;
        }
      }
      if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
        event.preventDefault();
        moveSelection(-1);
        return;
      }
      if (event.key === "ArrowRight" || event.key === "ArrowDown") {
        event.preventDefault();
        moveSelection(1);
        return;
      }
      if (event.key === "Enter" && !event.repeat) {
        const button =
          target instanceof Element ? target.closest("button") : null;
        if (button && !button.classList.contains("storage-card")) return;
        if (!selected) return;
        event.preventDefault();
        openConfirm(selected);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dialogOpen, moveSelection, openConfirm, selected]);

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

  const onRailWheel = useCallback((event) => {
    const rail = railRef.current;
    if (!rail) return;
    if (Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
    if (rail.scrollWidth <= rail.clientWidth) return;
    rail.scrollLeft += event.deltaY;
  }, []);

  const usageLabel = usage.length
    ? usage
        .map(
          (entry) =>
            `${entry.label} — ${formatBytes(entry.bytes)}, ${formatPercent(
              entry.percent,
            )}`,
        )
        .join("; ")
    : "нет данных";

  const selectedIsMissing =
    selected?.kind === "game" && !selected.installed;

  return (
    <section
      className="storage-pane"
      aria-labelledby="storage-title"
      aria-busy={loading || Boolean(busy)}
    >
      <div className="storage-stage" aria-hidden="true">
        <span className="storage-stage-glow" />
      </div>

      <header className="storage-hero">
        <div className="storage-hero-copy">
          <span className="storage-eyebrow">
            <i aria-hidden="true" />
            Библиотека Orbita
          </span>
          <h1 id="storage-title">Хранилище</h1>
          {loading && !items.length ? (
            <p className="storage-sub is-loading">
              <span className="storage-spinner" aria-hidden="true" />
              Сканируем папки библиотеки…
            </p>
          ) : (
            <p className="storage-sub">
              <strong>{formatBytes(totalBytes)}</strong>
              <span>занято</span>
              <i className="storage-sub-dot" aria-hidden="true" />
              <span>
                {pluralize(kindCounts.game, ["игра", "игры", "игр"])}
              </span>
              <i className="storage-sub-dot" aria-hidden="true" />
              <span>
                {pluralize(kindCounts.repack, [
                  "репак",
                  "репака",
                  "репаков",
                ])}
              </span>
              {kindCounts.download ? (
                <>
                  <i className="storage-sub-dot" aria-hidden="true" />
                  <span>
                    {pluralize(kindCounts.download, [
                      "загрузка",
                      "загрузки",
                      "загрузок",
                    ])}
                  </span>
                </>
              ) : null}
            </p>
          )}
        </div>
        <div className="storage-hero-side">
          <button
            type="button"
            className="storage-refresh"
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
            <span>{loading ? "Сканируем…" : "Обновить"}</span>
          </button>
        </div>
      </header>

      <section className="storage-usage" aria-label="Использование диска">
        <div className="storage-usage-head">
          <span className="storage-usage-label">
            <Icon name="drive" />
            Использование диска
          </span>
          <span className="storage-usage-total">
            <span>занято</span>
            <strong>{formatBytes(totalBytes)}</strong>
          </span>
        </div>
        <div
          className={`storage-usage-track${
            loading && !items.length ? " is-loading" : ""
          }`}
          role="img"
          aria-label={`Занято ${formatBytes(totalBytes)}. ${usageLabel}`}
        >
          {loading && !items.length ? (
            <span className="storage-usage-seg is-empty" />
          ) : usage.length === 0 || totalBytes <= 0 ? (
            <span className="storage-usage-seg is-empty" />
          ) : (
            usage
              .filter((entry) => entry.bytes > 0)
              .map((entry) => (
                <span
                  key={entry.id}
                  className={`storage-usage-seg is-${entry.id}`}
                  style={{ flexGrow: Math.max(entry.bytes, 0.001) }}
                  title={`${entry.label}: ${formatBytes(
                    entry.bytes,
                  )} (${formatPercent(entry.percent)})`}
                />
              ))
          )}
        </div>
        <div className="storage-usage-legend">
          {usage.length ? (
            usage.map((entry) => (
              <span
                className={`storage-usage-key is-${entry.id}`}
                key={entry.id}
              >
                <i aria-hidden="true" />
                <b>{entry.label}</b>
                <span>{formatBytes(entry.bytes)}</span>
                <em>{formatPercent(entry.percent)}</em>
              </span>
            ))
          ) : (
            <span className="storage-usage-note">
              Разбивка появится после сканирования
            </span>
          )}
          <span className="storage-usage-legend-spacer" />
          <span className="storage-usage-count">
            {pluralize(items.length, ["элемент", "элемента", "элементов"])}
          </span>
        </div>
      </section>

      <div className="storage-toolbar">
        <div className="storage-search">
          <Icon name="search" />
          <label className="storage-visually-hidden" htmlFor="storage-search">
            Поиск по названию или пути
          </label>
          <input
            id="storage-search"
            type="search"
            value={query}
            autoComplete="off"
            spellCheck="false"
            placeholder="Поиск по названию или пути"
            disabled={loading && !items.length}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                setQuery("");
                event.currentTarget.blur();
              }
            }}
          />
          {query ? (
            <button
              type="button"
              className="storage-search-clear"
              aria-label="Очистить поиск"
              onClick={() => setQuery("")}
            >
              <Icon name="close" />
            </button>
          ) : null}
        </div>

        <div
          className="storage-filter"
          role="group"
          aria-label="Фильтр по платформе"
        >
          {PLATFORM_FILTERS.map((entry) => (
            <button
              key={entry.id}
              type="button"
              aria-pressed={platform === entry.id}
              disabled={loading && !items.length}
              onClick={() => setPlatform(entry.id)}
            >
              <span>{entry.label}</span>
              <span className="storage-filter-count">
                {counts[entry.id] || 0}
              </span>
            </button>
          ))}
        </div>

        <span className="storage-toolbar-spacer" />

        <div
          className="storage-sort"
          role="group"
          aria-label="Сортировка списка"
        >
          {SORTS.map((entry) => (
            <button
              key={entry.id}
              type="button"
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

      {error && items.length ? (
        <div className="storage-alert is-error" role="alert">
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

      <div className="storage-body">
        <div className="storage-library">
          <div className="storage-library-head">
            <span>
              {visible.length === items.length
                ? pluralize(items.length, [
                    "элемент",
                    "элемента",
                    "элементов",
                  ])
                : `Показано ${visible.length} из ${items.length}`}
            </span>
            <span>{formatBytes(visibleBytes)} в выборке</span>
          </div>

          <div
            className="storage-rail"
            ref={railRef}
            onWheel={onRailWheel}
            role="region"
            aria-label="Элементы хранилища"
          >
            {loading && !items.length ? (
              <RailSkeleton />
            ) : error && !items.length ? (
              <div className="storage-state is-error" role="alert">
                <span className="storage-state-icon is-danger">
                  <Icon name="alert" />
                </span>
                <h3>Не удалось прочитать хранилище</h3>
                <p>{error}</p>
                <button
                  type="button"
                  className="storage-state-button"
                  onClick={() => load()}
                >
                  Повторить
                </button>
              </div>
            ) : !items.length ? (
              <div className="storage-state">
                <span className="storage-state-icon">
                  <Icon name="drive" />
                </span>
                <h3>Хранилище пусто</h3>
                <p>
                  Orbita не нашла игры в папках библиотеки. Добавьте файлы в
                  roms/, games/pc или games/ps4 — они появятся здесь.
                </p>
              </div>
            ) : !visible.length ? (
              <div className="storage-state">
                <span className="storage-state-icon">
                  <Icon name="search" />
                </span>
                <h3>Ничего не найдено</h3>
                <p>Измените запрос или сбросьте фильтр платформы.</p>
                <button
                  type="button"
                  className="storage-state-button"
                  onClick={() => {
                    setQuery("");
                    setPlatform("all");
                  }}
                >
                  Сбросить фильтры
                </button>
              </div>
            ) : (
              <ul className="storage-rail-list">
                {visible.map((item) => {
                  const active = selected?.id === item.id;
                  const flag = cardFlag(item);
                  return (
                    <li key={item.id} className="storage-rail-item">
                      <button
                        type="button"
                        className={`storage-card ${platformClass(
                          item.platform,
                        )}${active ? " is-selected" : ""}`}
                        aria-pressed={active}
                        aria-label={`${item.title || "Без названия"}. ${platformLabel(
                          item.platform,
                        )}, ${formatBytes(item.size_bytes)}${
                          item.manual ? ", добавлено вручную" : ""
                        }${item.incomplete ? ", загрузка не завершена" : ""}`}
                        ref={(node) => {
                          if (node) cardRefs.current.set(item.id, node);
                          else cardRefs.current.delete(item.id);
                        }}
                        onClick={() => setSelectedId(item.id)}
                      >
                        <span className="storage-card-visual">
                          <StorageCover item={item} variant="card" />
                          <span
                            className="storage-card-shade"
                            aria-hidden="true"
                          />
                          <span className="storage-card-badges">
                            <span
                              className={`storage-plat ${platformClass(
                                item.platform,
                              )}`}
                            >
                              <i aria-hidden="true" />
                              {platformLabel(item.platform)}
                            </span>
                            {flag ? (
                              <span
                                className={`storage-flag is-${flag.tone}`}
                              >
                                {flag.label}
                              </span>
                            ) : null}
                          </span>
                        </span>
                        <span className="storage-card-title">
                          {item.title || "Без названия"}
                        </span>
                        <span className="storage-card-sub">
                          <span>{formatBytes(item.size_bytes)}</span>
                          <span
                            className="storage-card-dot"
                            aria-hidden="true"
                          />
                          <span>
                            {item.file_count
                              ? pluralFiles(item.file_count)
                              : KIND_LABELS[item.kind] || "Элемент"}
                          </span>
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <div className="storage-keyhints" aria-hidden="true">
            <span>
              <kbd className="storage-kbd">←</kbd>
              <kbd className="storage-kbd">→</kbd>
              выбор
            </span>
            <span>
              <kbd className="storage-kbd">Enter</kbd>
              действия
            </span>
            <span>
              <kbd className="storage-kbd">Esc</kbd>
              назад
            </span>
            <span className="storage-keyhints-spacer" />
            <span>Колесо мыши — прокрутка</span>
          </div>
        </div>

        <aside className="storage-detail" aria-label="Сведения об элементе">
          {loading && !items.length ? (
            <DetailSkeleton />
          ) : selected ? (
            <>
              <div
                className={`storage-detail-hero ${platformClass(
                  selected.platform,
                )}`}
              >
                <span className="storage-detail-hero-glow" aria-hidden="true" />
                <span className="storage-detail-watermark" aria-hidden="true">
                  {platformLabel(selected.platform)}
                </span>
                <span className="storage-detail-poster">
                  <StorageCover item={selected} variant="poster" />
                </span>
                <div className="storage-detail-hero-copy">
                  <span className="storage-detail-kicker">
                    Выбрано на диске
                  </span>
                  <h2 title={selected.title}>
                    {selected.title || "Без названия"}
                  </h2>
                  <span className="storage-detail-hero-meta">
                    <strong>{formatBytes(selected.size_bytes)}</strong>
                    <i aria-hidden="true" />
                    <span>{pluralFiles(selected.file_count)}</span>
                  </span>
                </div>
              </div>

              <div className="storage-detail-body">
                <div className="storage-detail-tags">
                  <span
                    className={`storage-plat ${platformClass(
                      selected.platform,
                    )}`}
                  >
                    <i aria-hidden="true" />
                    {platformLabel(selected.platform)}
                  </span>
                  <span className="storage-flag is-kind">
                    {KIND_LABELS[selected.kind] || "Элемент"}
                  </span>
                  {selected.manual ? (
                    <span className="storage-flag is-manual">вручную</span>
                  ) : null}
                  {selected.incomplete ? (
                    <span className="storage-flag is-warn">
                      не завершено
                    </span>
                  ) : null}
                  {selectedIsMissing ? (
                    <span className="storage-flag is-warn">нет файла</span>
                  ) : null}
                </div>

                <dl className="storage-facts">
                  <div className="storage-fact">
                    <dt>Тип</dt>
                    <dd>{KIND_LABELS[selected.kind] || "Элемент"}</dd>
                  </div>
                  <div className="storage-fact">
                    <dt>Файлов</dt>
                    <dd>{Number(selected.file_count) || 0}</dd>
                  </div>
                  <div className="storage-fact">
                    <dt>Запись</dt>
                    <dd>{selected.manual ? "Вручную" : "Библиотека"}</dd>
                  </div>
                  <div className="storage-fact">
                    <dt>Состояние</dt>
                    <dd
                      className={
                        selected.incomplete || selectedIsMissing
                          ? "is-warn"
                          : undefined
                      }
                    >
                      {selected.incomplete
                        ? "Не завершено"
                        : selectedIsMissing
                          ? "Нет файла"
                          : "На диске"}
                    </dd>
                  </div>
                </dl>

                <div className="storage-detail-path">
                  <span>Путь</span>
                  <code title={selected.path}>
                    {selected.path || "Путь не указан"}
                  </code>
                </div>

                <div className="storage-detail-path is-root">
                  <span>Раздел</span>
                  <code title={selected.root}>
                    {selected.root || "Не указан"}
                  </code>
                </div>

                {selected.incomplete ? (
                  <p className="storage-detail-note is-warn">
                    <Icon name="alert" />
                    Загрузка не завершена — файлы могут быть неполными.
                  </p>
                ) : null}

                {selectedIsMissing ? (
                  <p className="storage-detail-note is-warn">
                    <Icon name="alert" />
                    Файл запуска не найден на диске.
                  </p>
                ) : null}

                {selected.manual ? (
                  <p className="storage-detail-note">
                    <Icon name="eject" />
                    Запись можно убрать, не удаляя файлы с диска.
                  </p>
                ) : null}
              </div>

              <div className="storage-detail-actions">
                {selected.manual ? (
                  <button
                    type="button"
                    className="storage-action"
                    disabled={Boolean(busy)}
                    onClick={() => openConfirm(selected)}
                  >
                    <Icon name="eject" />
                    Убрать из библиотеки
                  </button>
                ) : null}
                <button
                  type="button"
                  className="storage-action is-danger"
                  disabled={Boolean(busy)}
                  onClick={() => openConfirm(selected)}
                >
                  <Icon name="trash" />
                  Удалить с диска
                </button>
                <p className="storage-detail-hint">
                  {selected.manual
                    ? "Файлы сохранятся, если убрать только запись."
                    : "Удаление файлов нельзя отменить."}
                </p>
              </div>
            </>
          ) : (
            <div className="storage-detail-empty">
              <span className="storage-state-icon">
                <Icon name="drive" />
              </span>
              <h3>{items.length ? "Выберите элемент" : "Пока пусто"}</h3>
              <p>
                {items.length
                  ? "Здесь появятся размер, путь и действия с файлами."
                  : "Добавьте игры в папки библиотеки, чтобы управлять ими."}
              </p>
            </div>
          )}
        </aside>
      </div>

      <footer className="storage-roots">
        <span className="storage-roots-label">
          <Icon name="drive" />
          Папки библиотеки
        </span>
        {roots.length ? (
          roots.map((root) => (
            <code className="storage-root-chip" key={root} title={root}>
              {root}
            </code>
          ))
        ) : (
          <span className="storage-roots-empty">не найдены</span>
        )}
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
