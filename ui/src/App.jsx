import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, backgroundFor, coverFor } from "./api";
import { copyToClipboard } from "./clipboard";
import SourcesSettings from "./SourcesSettings";
import StorageTab from "./StorageTab";
import orbitaLogo from "./assets/orbita-logo.jpg";
import orbitaMark from "./assets/orbita-mark.jpg";
import {
  CheckIcon,
  DownloadIcon,
  EllipsisIcon,
  GamepadIcon,
  PlayIcon,
  PlusIcon,
  PowerIcon,
  RefreshIcon,
  SearchIcon,
} from "./icons";

const TABS = [
  { id: "games", label: "Игры" },
  { id: "catalog", label: "Каталог" },
  { id: "storage", label: "Хранилище" },
  { id: "settings", label: "Настройки" },
];

const PLATFORM_FILTERS = [
  { id: "all", label: "Все" },
  { id: "nes", label: "NES" },
  { id: "ps4", label: "PS4" },
  { id: "pc", label: "PC" },
];

const PLATFORM_LABELS = { nes: "NES", ps4: "PS4", pc: "PC" };

const CARD_WIDTH = 132;
const CARD_GAP = 18;
// Keep in sync with .card flex-basis and .track gap in styles.css.
const CARD_STEP = CARD_WIDTH + CARD_GAP;
const GAMES_PAGE_SIZE = 60;

function platformLabel(platform) {
  return PLATFORM_LABELS[platform] || "NES";
}

function sourceLink(item) {
  return item?.download_uri || item?.magnet || null;
}

function applySourceDownload(item, download) {
  if (!item?.remote || !download) return item;
  if (download.status === "downloading") {
    return {
      ...item,
      status: "downloading",
      progress:
        download.total > 0
          ? Math.min(1, download.received / download.total)
          : 0,
      installed: false,
      error: null,
    };
  }
  if (download.status === "paused") {
    return {
      ...item,
      status: "paused",
      progress:
        download.total > 0
          ? Math.min(1, download.received / download.total)
          : item.progress || 0,
      installed: false,
      error: null,
    };
  }
  if (download.status === "installed") {
    const file = download.path ? download.path.split("/").pop() : item.file;
    return {
      ...item,
      status: "installed",
      installed: true,
      progress: 1,
      game_id: download.game_id || item.game_id,
      file,
      installer: item.installer || /^setup/i.test(file || ""),
      error: null,
    };
  }
  if (download.status === "failed") {
    return {
      ...item,
      status: "failed",
      progress: 0,
      installed: false,
      error: download.error || "Ошибка загрузки",
    };
  }
  return item;
}

function platformMeta(item, tab) {
  const platform = platformLabel(item?.platform);
  if (tab === "catalog") {
    return [platform, item?.author, item?.genre, item?.size]
      .filter(Boolean)
      .join(" · ");
  }
  if (item?.remote) {
    return [
      platform,
      item.source_name,
      item.file_size || item.size,
      item.upload_date,
    ]
      .filter(Boolean)
      .join(" · ");
  }
  if (item?.platform === "ps4") {
    return [
      "PlayStation 4",
      item.serial || item.folder || "eboot.bin",
      item.size,
    ]
      .filter(Boolean)
      .join(" · ");
  }
  if (item?.platform === "pc") {
    return ["PC", item.folder || item.file, item.size]
      .filter(Boolean)
      .join(" · ");
  }
  return [
    "Nintendo NES / Dendy",
    item?.mapper,
    item?.size,
    item?.unverified ? "unverified" : null,
  ]
    .filter(Boolean)
    .join(" · ");
}

// Deterministic monochrome art direction for games without a generated cover.
// Every card/background gets its own slowly moving light instead of a static
// fallback, so transitions stay alive across the whole library.
function fallbackVars(title) {
  const text = String(title || "?");
  let hash = 2166136261;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  hash >>>= 0;
  return {
    "--fallback-x": `${22 + (hash % 56)}%`,
    "--fallback-y": `${16 + ((hash >>> 8) % 60)}%`,
    "--fallback-angle": `${118 + ((hash >>> 16) % 96)}deg`,
    "--fallback-delay": `${-((hash >>> 24) % 90) / 10}s`,
  };
}

function clamp(value, min, max) {
  return Math.min(Math.max(value, min), max);
}

function initialOf(title) {
  const letter = displayTitle(title).match(/\p{L}/u);
  return letter ? letter[0].toUpperCase() : "?";
}

const PROTECTED_NUMERIC_TITLES = [
  "1941",
  "1942",
  "1943",
  "1944",
  "19xx",
  "720",
  "2010",
  "2020",
  "8 eyes",
  "3-d worldrunner",
  "3 d worldrunner",
  "3 d world runner",
  "4 nin uchi mahjong",
  "6 in 1",
  "10-yard fight",
  "10 yard fight",
  "100 world story",
];

function isProtectedNumericTitle(value) {
  const lower = value.toLocaleLowerCase("ru");
  return PROTECTED_NUMERIC_TITLES.some(
    (title) =>
      lower === title ||
      lower.startsWith(`${title} `) ||
      lower.startsWith(`${title}:`) ||
      lower.startsWith(`${title} -`),
  );
}

function displayTitle(title) {
  const value = String(title ?? "").trim().replace(/\s+/g, " ");
  if (!value || isProtectedNumericTitle(value)) return value;
  const match = value.match(/^\d{1,4}[_\-\s]+(?=\p{L})(.+)$/u);
  if (!match) return value;
  const rest = match[1]
    .replace(/[_-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/\b([a-zа-яё])\b/gu, (letter) => letter.toUpperCase());
  if (rest.length < 3 || !/\p{L}{2}/u.test(rest)) return value;
  return rest;
}

function normalizeSearch(value) {
  return String(value ?? "").toLocaleLowerCase("ru");
}

function useClock() {
  const [time, setTime] = useState(() => new Date());
  useEffect(() => {
    const id = setInterval(() => setTime(new Date()), 1000);
    return () => clearInterval(id);
  }, []);
  return time.toLocaleTimeString("ru-RU", {
    hour: "2-digit",
    minute: "2-digit",
  });
}

function useGamepad(handlers, enabled = true) {
  const [connected, setConnected] = useState(false);
  const latest = useRef(handlers);
  latest.current = handlers;

  useEffect(() => {
    if (!enabled) return undefined;
    let frame = 0;
    let previous = {};
    let held = { left: 0, right: 0 };
    let padSeen = false;
    let readyAt = 0;

    const press = (key, action, repeatable = false, now = 0) => {
      const active = !!key;
      if (active && !previous[action]) {
        previous[action] = true;
        latest.current[action]?.();
        if (repeatable) held[action] = now + 330;
      } else if (!active && previous[action]) {
        previous[action] = false;
        held[action] = 0;
      } else if (active && repeatable && now >= (held[action] || 0)) {
        latest.current[action]?.();
        held[action] = now + 150;
      }
    };

    const poll = () => {
      const now = performance.now();
      const pads = navigator.getGamepads ? navigator.getGamepads() : [];
      const pad = Array.from(pads).find((item) => item && item.connected);
      setConnected((value) => (value === !!pad ? value : !!pad));
      if (pad && !padSeen) {
        padSeen = true;
        readyAt = now + 900;
        previous = {};
        held = { left: 0, right: 0 };
      } else if (!pad) {
        padSeen = false;
        previous = {};
        held = { left: 0, right: 0 };
      }
      if (pad) {
        const button = (index) => !!pad.buttons[index]?.pressed;
        const states = {
          onPrev: button(14),
          onNext: button(15),
          onTabPrev: button(4),
          onTabNext: button(5),
          onConfirm: button(0),
          onBack: button(1),
          onMenu: button(3) || button(9),
          onSearch: button(8),
          onUp: button(12),
          onDown: button(13),
        };
        if (now < readyAt) {
          previous = { ...states };
        } else {
          press(states.onPrev, "onPrev", false, now);
          press(states.onNext, "onNext", false, now);
          press(states.onTabPrev, "onTabPrev", false, now);
          press(states.onTabNext, "onTabNext", false, now);
          press(states.onConfirm, "onConfirm", false, now);
          press(states.onBack, "onBack", false, now);
          press(states.onMenu, "onMenu", false, now);
          press(states.onSearch, "onSearch", false, now);
          press(states.onUp, "onUp", false, now);
          press(states.onDown, "onDown", false, now);
        }
      }
      frame = requestAnimationFrame(poll);
    };

    const onConnected = () => setConnected(true);
    const onDisconnected = () => setConnected(false);
    window.addEventListener("gamepadconnected", onConnected);
    window.addEventListener("gamepaddisconnected", onDisconnected);
    frame = requestAnimationFrame(poll);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("gamepadconnected", onConnected);
      window.removeEventListener("gamepaddisconnected", onDisconnected);
    };
  }, [enabled]);

  return connected;
}

function Art({ url, title, className = "" }) {
  const [failed, setFailed] = useState(false);
  useEffect(() => setFailed(false), [url]);
  return (
    <div className={`art ${className}`}>
      <div className="art-fallback" style={fallbackVars(title)}>
        <span className="fallback-letter">{initialOf(title)}</span>
        <span className="fallback-title">{title}</span>
      </div>
      {url && !failed ? (
        <img
          key={url}
          src={url}
          alt=""
          draggable="false"
          loading="eager"
          onError={() => setFailed(true)}
        />
      ) : null}
    </div>
  );
}

function Ambient({ url, title }) {
  const key = useRef(1);
  const currentRef = useRef({ key: 0, url, title });
  const [current, setCurrent] = useState(currentRef.current);
  const [previous, setPrevious] = useState(null);

  useEffect(() => {
    if (currentRef.current.url === url && currentRef.current.title === title) {
      return undefined;
    }
    const old = currentRef.current;
    const next = { key: key.current++, url, title };
    currentRef.current = next;
    setPrevious(old);
    setCurrent(next);
    const id = setTimeout(() => setPrevious(null), 430);
    return () => clearTimeout(id);
  }, [url, title]);

  const renderLayer = (layer, isCurrent) => (
    <div
      key={layer.key}
      className={`ambient-layer ${layer.url ? "with-art" : "fallback"} ${
        isCurrent ? "is-current" : ""
      }`}
      style={{
        ...fallbackVars(layer.title),
        ...(layer.url ? { backgroundImage: `url("${layer.url}")` } : {}),
      }}
    >
      {!layer.url ? (
        <>
          <div className="ambient-glow" />
          <span className="ambient-letter">{initialOf(layer.title)}</span>
        </>
      ) : null}
    </div>
  );

  return (
    <div className="ambient" aria-hidden="true">
      {previous ? renderLayer(previous, false) : null}
      {renderLayer(current, true)}
      <div className="ambient-shade" />
      <div className="ambient-top" />
    </div>
  );
}

function PlatformFilter({ value, onChange, disabled }) {
  return (
    <div className="platform-filter" role="group" aria-label="Фильтр платформ">
      {PLATFORM_FILTERS.map((item) => (
        <button
          key={item.id}
          type="button"
          className={value === item.id ? "active" : ""}
          aria-pressed={value === item.id}
          disabled={disabled}
          onClick={() => onChange(item.id)}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

function TopBar({ tab, onTab, connected, clock, onSearch, platform, onPlatform, running }) {
  return (
    <header className="topbar">
      <div className="top-left">
        <div className="brand" aria-label="Orbita">
          <img className="brand-mark" src={orbitaMark} alt="" />
          <span>Orbita</span>
        </div>
        <nav className="tabs" aria-label="Разделы">
          {TABS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`tab ${tab === item.id ? "active" : ""}`}
              onClick={() => onTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </nav>
      </div>
      <div className="system">
        {tab === "games" ? (
          <PlatformFilter
            value={platform}
            onChange={onPlatform}
            disabled={!!running}
          />
        ) : null}
        <button
          type="button"
          className="search-button"
          aria-label="Поиск"
          title="Поиск (/)"
          onClick={onSearch}
        >
          <SearchIcon size={18} />
        </button>
        <span className="clock">{clock}</span>
        <GamepadIcon active={connected} />
      </div>
    </header>
  );
}

function Carousel({ items, selected, onSelect, onActivate, catalog = false }) {
  const track = useRef(null);
  const [hovered, setHovered] = useState(null);
  const start = Math.max(0, selected - 8);
  const end = Math.min(items.length, selected + 20);
  const visible = items.slice(start, end);
  // The track always travels by the global index. The leading spacer occupies
  // exactly the space of the cards sliced off the front (including their gaps),
  // so the visible cards keep their on-screen positions when the window slides.
  const leadingSpacer = start > 0 ? start * CARD_STEP - CARD_GAP : 0;

  const handleWheel = (event) => {
    if (Math.abs(event.deltaY) < Math.abs(event.deltaX)) return;
    event.preventDefault();
    if (event.deltaY > 0) onSelect(selected + 1);
    if (event.deltaY < 0) onSelect(selected - 1);
  };

  return (
    <div className="carousel" onWheel={handleWheel}>
      <div
        ref={track}
        className="track"
        style={{
          transform: `translate3d(${-selected * CARD_STEP}px, 0, 0)`,
        }}
      >
        {leadingSpacer > 0 ? (
          <div
            className="track-spacer"
            aria-hidden="true"
            style={{ width: `${leadingSpacer}px` }}
          />
        ) : null}
        {visible.map((item, localIndex) => {
          const index = start + localIndex;
          const active = index === selected;
          const status = item.status;
          const downloading = status === "downloading";
          const paused = status === "paused";
          const rawProgress = Number(item.progress);
          const progress = Number.isFinite(rawProgress)
            ? Math.min(1, Math.max(0, rawProgress))
            : 0;
          return (
            <button
              key={`${item.id}-${index}`}
              type="button"
              className={`card ${active ? "is-active" : ""} ${
                hovered === index ? "is-hovered" : ""
              }`}
              aria-label={displayTitle(item.title)}
              aria-current={active ? "true" : undefined}
              tabIndex={active ? 0 : -1}
              onMouseEnter={() => setHovered(index)}
              onMouseLeave={() => setHovered(null)}
              onClick={() => {
                if (active) {
                  onActivate();
                } else {
                  onSelect(index);
                }
              }}
            >
              <Art url={item.cover} title={displayTitle(item.title)} />
              {downloading || paused ? (
                <span
                  className={`card-progress ${paused ? "is-paused" : ""}`}
                  aria-hidden="true"
                >
                  <i style={{ width: `${Math.round(progress * 100)}%` }} />
                </span>
              ) : null}
              <span
                className={`card-platform platform-${item.platform || "nes"}`}
              >
                {platformLabel(item.platform)}
              </span>
              {item.launch_flags?.length ? (
                <span
                  className="card-exe-warning"
                  title={item.launch_flags.join(" · ")}
                >
                  exe !
                </span>
              ) : null}
              {item.installer ? (
                <span className="card-installer">Репак</span>
              ) : null}
              {item.incomplete ? (
                <span className="card-incomplete">Не завершено</span>
              ) : null}
              {item.unverified ? (
                <span className="card-unverified" title="Формат не проверен">
                  unverified
                </span>
              ) : null}
              {item.remote ? (
                <span className="card-size">{item.file_size || item.size}</span>
              ) : null}
              {catalog ? (
                <span className={`card-status ${status}`}>
                  {status === "installed" ? <CheckIcon /> : null}
                  {status === "failed" ? <b>!</b> : null}
                </span>
              ) : null}
            </button>
          );
        })}
      </div>
    </div>
  );
}

function Cta({ children, onClick, disabled, icon, glass = false }) {
  return (
    <button
      type="button"
      className={`cta ${glass ? "glass" : ""}`}
      onClick={onClick}
      disabled={disabled}
    >
      {icon}
      <span>{children}</span>
    </button>
  );
}

function Menu({
  tab,
  item,
  game,
  onClose,
  onRefresh,
  onCatalog,
  onAdd,
  onRemove,
  onQuit,
  running,
}) {
  const [confirmRemove, setConfirmRemove] = useState(false);
  return (
    <>
      <button
        type="button"
        className="menu-scrim"
        aria-label="Закрыть меню"
        onClick={onClose}
      />
      <div className="menu" role="dialog" aria-label="Дополнительно">
        {tab === "catalog" && item ? (
          <div className="menu-note">
            <p>{item.description}</p>
            <span>
              {[item.author, item.genre].filter(Boolean).join(" · ")}
              {item.remote
                ? " · ссылка из источника"
                : item.library
                  ? " · локальная игра"
                  : " · только freeware / homebrew"}
            </span>
          </div>
        ) : null}
        {tab === "games" && game ? (
          <div className="menu-note">
            <p>
              {displayTitle(game.title)}
              <span className={`inline-platform platform-${game.platform || "nes"}`}>
                {platformLabel(game.platform)}
              </span>
            </p>
            <span>{platformMeta(game, "games")}</span>
            {game.remote ? (
              <span className="remote-note">
                источник: {game.source_name} · {game.torrent ? "torrent" : "ссылка"}
              </span>
            ) : null}
            {game.installer ? (
              <span className="remote-note">
                репак · запустит установщик, после установки игра появится в библиотеке
              </span>
            ) : null}
            {game.manual ? <span className="menu-manual">добавлено вручную</span> : null}
          </div>
        ) : null}
        <button type="button" className="menu-item" onClick={onRefresh}>
          <RefreshIcon />
          <span>{tab === "catalog" ? "Обновить каталог" : "Обновить библиотеку"}</span>
        </button>
        {tab === "games" ? (
          <button type="button" className="menu-item" onClick={onAdd}>
            <PlusIcon />
            <span>Добавить игру вручную</span>
          </button>
        ) : null}
        {tab === "games" ? (
          <button type="button" className="menu-item" onClick={onCatalog}>
            <DownloadIcon />
            <span>Открыть каталог</span>
          </button>
        ) : null}
        {tab === "games" && game?.manual ? (
          <button
            type="button"
            className="menu-item danger"
            onClick={() => {
              if (confirmRemove) {
                onRemove();
              } else {
                setConfirmRemove(true);
              }
            }}
          >
            <span>
              {confirmRemove ? "Точно удалить из библиотеки?" : "Удалить из библиотеки"}
            </span>
          </button>
        ) : null}
        <button type="button" className="menu-item" onClick={onQuit} disabled={!!running}>
          <PowerIcon />
          <span>Выход</span>
        </button>
      </div>
    </>
  );
}

function SearchOverlay({
  scope,
  query,
  onQuery,
  results,
  index,
  total = 0,
  loading = false,
  onMove,
  onHover,
  onSelect,
  onClose,
  inputRef,
}) {
  const catalog = scope === "catalog";
  const placeholder = catalog ? "Поиск по всему каталогу" : "Поиск игр";
  const showCount = query.trim().length > 0 && total > 0;

  const handleKeyDown = (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      event.stopPropagation();
      onMove(event.key === "ArrowDown" ? 1 : -1);
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      onSelect(index);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      event.stopPropagation();
    }
  };

  return (
    <div
      className="search-scrim"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        className="search-panel"
        role="dialog"
        aria-modal="true"
        aria-label={placeholder}
      >
        <div className="search-field">
          <SearchIcon size={20} />
          <input
            ref={inputRef}
            className="search-input"
            type="text"
            value={query}
            placeholder={placeholder}
            aria-label={placeholder}
            autoComplete="off"
            spellCheck="false"
            onChange={(event) => onQuery(event.target.value)}
            onKeyDown={handleKeyDown}
          />
          {loading ? (
            <span className="search-count" aria-live="polite">
              Поиск…
            </span>
          ) : showCount ? (
            <span className="search-count" aria-live="polite">
              Найдено {total}
            </span>
          ) : null}
        </div>
        {results.length ? (
          <div className="search-results" role="listbox" aria-label="Результаты поиска">
            {results.map((result, rowIndex) => {
              const item = result.item;
              const meta = catalog
                ? [
                    platformLabel(item.platform),
                    item.source_name,
                    item.author && item.author !== item.source_name
                      ? item.author
                      : "",
                    item.genre,
                    item.size,
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : platformMeta(item, "games");
              return (
                <button
                  key={`${catalog ? "catalog" : "game"}-${
                    item.id ?? result.sourceIndex
                  }`}
                  type="button"
                  role="option"
                  aria-selected={rowIndex === index}
                  className={`search-row ${rowIndex === index ? "active" : ""}`}
                  onMouseEnter={() => onHover(rowIndex)}
                  onClick={() => onSelect(rowIndex)}
                >
                  <span className="search-row-title">
                    {displayTitle(item.title) || "Без названия"}
                  </span>
                  <span className="search-row-meta">{meta}</span>
                </button>
              );
            })}
          </div>
        ) : (
          <div className="search-empty">
            {loading ? "Ищем игры…" : "Ничего не найдено"}
          </div>
        )}
      </div>
    </div>
  );
}

function Toggle({ checked, label, onChange }) {
  return (
    <button
      type="button"
      className={`toggle ${checked ? "on" : ""}`}
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
    >
      <span />
    </button>
  );
}

function RunnerSettings({ runnerConfig, onSave, showToast }) {
  const [drafts, setDrafts] = useState([]);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setDrafts(
      (runnerConfig?.runners || []).map((runner) => ({
        ...runner,
        argsText: (runner.args || []).join("\n"),
      })),
    );
  }, [runnerConfig]);

  const update = (index, key, value) => {
    setDrafts((current) =>
      current.map((runner, runnerIndex) =>
        runnerIndex === index ? { ...runner, [key]: value } : runner,
      ),
    );
  };

  const save = async () => {
    if (saving) return;
    setSaving(true);
    try {
      const payload = drafts.map((runner) => ({
        id: runner.id,
        label: runner.label,
        platform: runner.platform,
        path: runner.path,
        args: runner.argsText
          .split("\n")
          .map((line) => line.trim())
          .filter(Boolean),
        builtin: !!runner.builtin,
        enabled: runner.enabled !== false,
        description: runner.description,
      }));
      await onSave(payload);
      showToast("Раннеры сохранены");
    } catch (error) {
      showToast(error.message);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="runners-pane">
      <div className="settings-section-head">
        <div>
          <h2>Раннеры / Платформы</h2>
          <p>
            Путь к бинарнику и аргументы запуска. В аргументах используй{" "}
            <code>{"{rom}"}</code> — он заменится на ROM, eboot.bin или
            исполняемый файл.
          </p>
        </div>
      </div>
      <div className="runner-list">
        {drafts.map((runner, index) => (
          <article className="runner-card" key={runner.id}>
            <header className="runner-head">
              <div>
                <div className="runner-title">
                  <span>{runner.label}</span>
                  <span
                    className={`platform-badge platform-${runner.platform}`}
                  >
                    {platformLabel(runner.platform)}
                  </span>
                </div>
                <p>{runner.description}</p>
              </div>
              <span
                className={`runner-state ${
                  runner.available ? "is-ready" : "is-missing"
                }`}
              >
                <i />
                {runner.available ? "доступен" : "не найден"}
              </span>
            </header>
            <label className="runner-field">
              <span>Путь к бинарнику</span>
              <input
                type="text"
                value={runner.path}
                spellCheck="false"
                placeholder={
                  runner.builtin
                    ? "встроенное ядро Orbita"
                    : runner.platform === "pc"
                      ? "пусто = запускать {rom} напрямую"
                      : "/usr/bin/shadps4"
                }
                onChange={(event) =>
                  update(index, "path", event.target.value)
                }
              />
            </label>
            <label className="runner-field">
              <span>Аргументы · по одному на строку</span>
              <textarea
                rows={3}
                value={runner.argsText}
                spellCheck="false"
                placeholder={"{rom}"}
                onChange={(event) =>
                  update(index, "argsText", event.target.value)
                }
              />
            </label>
            {runner.builtin ? (
              <p className="runner-hint">
                Пустой путь использует текущий бинарник Orbita. Внутренние
                флаги масштаба и fullscreen добавляются автоматически.
              </p>
            ) : null}
          </article>
        ))}
      </div>
      <div className="runner-actions">
        <span className="runner-config-path">
          {runnerConfig?.path || "~/.config/orbita/runners.json"}
        </span>
        <button
          type="button"
          className="cta"
          onClick={save}
          disabled={saving}
        >
          {saving ? "Сохраняем…" : "Сохранить раннеры"}
        </button>
      </div>
    </div>
  );
}

function Settings({
  settings,
  dirs,
  platformDirs,
  connected,
  onToggle,
  runnerConfig,
  onSaveRunners,
  onAddGame,
  showToast,
  sources,
  sourcesPath,
  onAddSource,
  onToggleSource,
  onRefreshSource,
  onRemoveSource,
  onAddLegalSource,
}) {
  const [section, setSection] = useState("general");
  return (
    <section className="settings">
      <div className="settings-head">
        <h1>Настройки</h1>
        <div className="settings-tabs" role="tablist" aria-label="Разделы настроек">
          <button
            type="button"
            role="tab"
            aria-selected={section === "general"}
            className={section === "general" ? "active" : ""}
            onClick={() => setSection("general")}
          >
            Общие
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={section === "sources"}
            className={section === "sources" ? "active" : ""}
            onClick={() => setSection("sources")}
          >
            Источники
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={section === "runners"}
            className={section === "runners" ? "active" : ""}
            onClick={() => setSection("runners")}
          >
            Раннеры / Платформы
          </button>
        </div>
      </div>
      <div className="settings-scroll">
        {section === "general" ? (
          <div className="settings-list">
            <div className="setting-row">
              <div>
                <div className="setting-title">Звук</div>
                <div className="setting-sub">Выключить звук эмулятора</div>
              </div>
              <Toggle
                checked={settings.mute}
                label="Выключить звук"
                onChange={(value) => onToggle("mute", value)}
              />
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Полный экран</div>
                <div className="setting-sub">
                  Запускать игру в полноэкранном режиме
                </div>
              </div>
              <Toggle
                checked={settings.fullscreen}
                label="Полный экран"
                onChange={(value) => onToggle("fullscreen", value)}
              />
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Геймпад</div>
                <div className="setting-sub">
                  {connected ? "Подключён" : "Не подключён"}
                </div>
              </div>
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Добавить игру вручную</div>
                <div className="setting-sub">
                  NES-файл, папка PS4 с eboot.bin или PC-исполняемый файл
                </div>
              </div>
              <button type="button" className="glass-button" onClick={onAddGame}>
                <PlusIcon />
                <span>Добавить</span>
              </button>
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Папки NES</div>
                <div className="setting-sub ellipsis">
                  {dirs.length ? dirs.join("  ·  ") : "roms/nes  ·  roms/"}
                </div>
              </div>
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Папки PS4</div>
                <div className="setting-sub ellipsis">
                  {(platformDirs?.ps4 || []).join("  ·  ") || "roms/ps4"}
                </div>
              </div>
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Папки PC</div>
                <div className="setting-sub ellipsis">
                  {(platformDirs?.pc || []).join("  ·  ") || "games/pc"}
                </div>
              </div>
            </div>
            <div className="setting-row">
              <div>
                <div className="setting-title">Версия</div>
                <div className="setting-sub">
                  Orbita 0.2.0 · NES · PS4 · PC
                </div>
              </div>
            </div>
          </div>
        ) : section === "sources" ? (
          <SourcesSettings
            sources={sources}
            sourcesPath={sourcesPath}
            onAdd={onAddSource}
            onToggle={onToggleSource}
            onRefresh={onRefreshSource}
            onRemove={onRemoveSource}
            onAddLegal={onAddLegalSource}
          />
        ) : (
          <RunnerSettings
            runnerConfig={runnerConfig}
            onSave={onSaveRunners}
            showToast={showToast}
          />
        )}
      </div>
    </section>
  );
}

function AddGameModal({ onClose, onSubmit }) {
  const [title, setTitle] = useState("");
  const [platform, setPlatform] = useState("pc");
  const [path, setPath] = useState("");
  const [cover, setCover] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const submit = async (event) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await onSubmit({
        title,
        platform,
        path,
        cover: cover.trim() || null,
      });
    } catch (submitError) {
      setError(submitError.message);
      setBusy(false);
    }
  };

  return (
    <div
      className="modal-scrim"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <form className="add-modal" onSubmit={submit} role="dialog" aria-modal="true">
        <div className="modal-head">
          <div>
            <h2>Добавить игру</h2>
            <p>Название, платформа и путь к файлу запуска.</p>
          </div>
          <button
            type="button"
            className="modal-close"
            aria-label="Закрыть"
            onClick={onClose}
          >
            ×
          </button>
        </div>
        <label className="modal-field">
          <span>Название</span>
          <input
            type="text"
            value={title}
            autoFocus
            placeholder="Например, Hollow Knight"
            onChange={(event) => setTitle(event.target.value)}
          />
        </label>
        <label className="modal-field">
          <span>Платформа</span>
          <select
            value={platform}
            onChange={(event) => setPlatform(event.target.value)}
          >
            <option value="pc">PC · Linux / Wine / Proton</option>
            <option value="ps4">PS4 · ShadPS4</option>
            <option value="nes">NES · Orbita Core</option>
          </select>
        </label>
        <label className="modal-field">
          <span>Путь к файлу запуска</span>
          <input
            type="text"
            value={path}
            spellCheck="false"
            placeholder={
              platform === "ps4"
                ? "/games/ps4/Game/eboot.bin или папка игры"
                : platform === "pc"
                  ? "/games/pc/Game/start.sh"
                  : "/roms/nes/game.nes"
            }
            onChange={(event) => setPath(event.target.value)}
          />
        </label>
        <label className="modal-field">
          <span>Обложка · необязательно</span>
          <input
            type="text"
            value={cover}
            spellCheck="false"
            placeholder="/games/pc/Game/cover.png"
            onChange={(event) => setCover(event.target.value)}
          />
        </label>
        <p className="modal-hint">
          Для PS4 можно указать папку игры — Orbita найдёт eboot.bin,
          icon0.png и pic1.png. Для PC подойдёт исполняемый файл, AppImage
          или .sh.
        </p>
        {error ? <p className="modal-error">{error}</p> : null}
        <div className="modal-actions">
          <button type="button" className="ghost-button" onClick={onClose}>
            Отмена
          </button>
          <button type="submit" className="cta" disabled={busy}>
            {busy ? "Добавляем…" : "Добавить"}
          </button>
        </div>
      </form>
    </div>
  );
}

export default function App() {
  const [tab, setTab] = useState("games");
  const [games, setGames] = useState([]);
  const [gamesTotal, setGamesTotal] = useState(0);
  const [libraryRevision, setLibraryRevision] = useState(0);
  const [catalog, setCatalog] = useState([]);
  const [catalogTotal, setCatalogTotal] = useState(0);
  const [dirs, setDirs] = useState([]);
  const [platformDirs, setPlatformDirs] = useState({});
  const [platformFilter, setPlatformFilter] = useState("all");
  const [runnerConfig, setRunnerConfig] = useState({ runners: [], path: "" });
  const [sources, setSources] = useState([]);
  const [sourcesPath, setSourcesPath] = useState("");
  const [sourceDownloads, setSourceDownloads] = useState({});
  const [gameIndex, setGameIndex] = useState(0);
  const [catalogIndex, setCatalogIndex] = useState(0);
  const [settings, setSettings] = useState({ mute: false, fullscreen: false });
  const [running, setRunning] = useState(null);
  const [runningPlatform, setRunningPlatform] = useState(null);
  const [bootPhase, setBootPhase] = useState("loading");
  const [bootMinElapsed, setBootMinElapsed] = useState(false);
  const [bootDataReady, setBootDataReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [toast, setToast] = useState(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [searchIndex, setSearchIndex] = useState(0);
  const [catalogSearch, setCatalogSearch] = useState(null);
  const [catalogSearchView, setCatalogSearchView] = useState(null);
  const [searchLoading, setSearchLoading] = useState(false);
  const clock = useClock();
  const padEnabled = !new URLSearchParams(window.location.search).has("nopad");
  const toastTimer = useRef(0);
  const prevRunning = useRef(false);
  const prevStatus = useRef(new Map());
  const searchInputRef = useRef(null);
  const catalogSearchViewRef = useRef(null);
  const libraryGeneration = useRef(0);
  const catalogLoading = useRef(false);
  const notifiedInstalled = useRef(new Set());

  const displayGames = useMemo(
    () =>
      games.map((game) =>
        applySourceDownload(
          {
            ...game,
            cover: coverFor(game),
            background: backgroundFor(game),
          },
          sourceDownloads[game.id],
        ),
      ),
    [games, sourceDownloads],
  );
  const selectedGame = displayGames[gameIndex] || null;
  const gameByFile = useMemo(
    () => new Map(displayGames.map((game) => [game.file, game])),
    [displayGames],
  );
  const catalogItems = catalogSearchView ? catalogSearchView.items : catalog;
  const catalogById = useMemo(
    () => new Map(catalog.map((item) => [item.id, item])),
    [catalog],
  );
  const displayCatalog = useMemo(
    () =>
      catalogItems.map((item) => {
        // Built-in store items keep their live status while a pinned search
        // result is shown. Source downloads are applied from sourceDownloads.
        const live = item.remote ? null : catalogById.get(item.id);
        const merged = live ? { ...item, ...live } : item;
        const installedGame = merged.installed
          ? gameByFile.get(merged.file)
          : null;
        return applySourceDownload(
          {
            ...merged,
            cover: installedGame?.cover || coverFor(merged),
          },
          sourceDownloads[merged.id],
        );
      }),
    [catalogItems, catalogById, gameByFile, sourceDownloads],
  );
  const selectedItem = displayCatalog[catalogIndex] || null;
  const activeItem = tab === "catalog" ? selectedItem : selectedGame;
  const ambientUrl =
    tab === "catalog"
      ? selectedItem?.cover
      : selectedGame?.background || selectedGame?.cover;
  const ambientTitle = displayTitle(activeItem?.title) || "Orbita";
  const searchScope = tab === "catalog" ? "catalog" : "games";
  const catalogQuery = searchScope === "catalog" ? query.trim() : "";
  const catalogServerActive = searchOpen && catalogQuery.length > 0;
  const catalogServerReady =
    catalogServerActive && catalogSearch?.query === catalogQuery;
  const catalogServerResults = useMemo(
    () => (catalogServerReady ? catalogSearch.results : []),
    [catalogServerReady, catalogSearch],
  );
  const catalogServerTotal = catalogServerReady ? catalogSearch.total : 0;

  const searchResults = useMemo(() => {
    if (!searchOpen) return [];
    if (searchScope === "catalog" && catalogServerActive) {
      return catalogServerResults.map((item, sourceIndex) => ({
        item,
        sourceIndex,
      }));
    }
    const source = searchScope === "catalog" ? displayCatalog : displayGames;
    const needle = normalizeSearch(query.trim());
    const limit = needle ? 8 : 6;
    const matches = [];
    for (let sourceIndex = 0; sourceIndex < source.length; sourceIndex += 1) {
      const item = source[sourceIndex];
      const haystack =
        searchScope === "catalog"
          ? normalizeSearch(`${item.title || ""} ${item.author || ""} ${item.genre || ""}`)
          : normalizeSearch(
              `${item.title || ""} ${item.file || ""} ${item.source_name || ""}`,
            );
      if (!needle || haystack.includes(needle)) {
        matches.push({ item, sourceIndex });
        if (matches.length >= limit) break;
      }
    }
    return matches;
  }, [
    searchOpen,
    searchScope,
    catalogServerActive,
    catalogServerResults,
    displayGames,
    displayCatalog,
    query,
  ]);

  useEffect(() => {
    catalogSearchViewRef.current = catalogSearchView;
  }, [catalogSearchView]);

  useEffect(() => {
    setCatalogIndex((current) => {
      const next = clamp(current, 0, Math.max(0, displayCatalog.length - 1));
      return next === current ? current : next;
    });
  }, [displayCatalog.length]);

  useEffect(() => {
    if (!searchOpen) return undefined;
    const id = requestAnimationFrame(() => {
      searchInputRef.current?.focus();
      searchInputRef.current?.select();
    });
    return () => cancelAnimationFrame(id);
  }, [searchOpen]);

  useEffect(() => {
    if (!searchOpen) return;
    setSearchIndex((current) => {
      const next = clamp(current, 0, Math.max(0, searchResults.length - 1));
      return next === current ? current : next;
    });
  }, [searchOpen, searchResults.length]);

  const showToast = useCallback((text) => {
    setToast({ text, id: Date.now() });
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 3400);
  }, []);

  useEffect(() => {
    if (!catalogServerActive) {
      setCatalogSearch(null);
      setSearchLoading(false);
      return undefined;
    }
    let cancelled = false;
    setSearchLoading(true);
    const id = window.setTimeout(async () => {
      try {
        const data = await api.searchCatalog(catalogQuery, 30);
        if (cancelled) return;
        const results = Array.isArray(data?.results) ? data.results : [];
        setCatalogSearch({
          query: catalogQuery,
          results,
          total: Number.isFinite(data?.total) ? data.total : results.length,
        });
      } catch (error) {
        if (!cancelled) showToast(error.message);
      } finally {
        if (!cancelled) setSearchLoading(false);
      }
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(id);
    };
  }, [catalogServerActive, catalogQuery, showToast]);

  const loadGames = useCallback(
    async (platform = platformFilter) => {
      const generation = ++libraryGeneration.current;
      const data = await api.games(0, GAMES_PAGE_SIZE, platform);
      if (generation !== libraryGeneration.current) return data;
      const items = data.games || [];
      setGames(items);
      setGamesTotal(
        Number.isFinite(data.total) ? data.total : items.length,
      );
      setDirs(data.dirs || []);
      if (data.library_dirs) setPlatformDirs(data.library_dirs);
      setGameIndex(0);
      setLibraryRevision((value) => value + 1);
      return data;
    },
    [platformFilter],
  );

  const refreshGameAt = useCallback(
    async (index) => {
      if (index < 0) return;
      const data = await api.games(index, 1, platformFilter);
      const game = (data.games || [])[0];
      if (!game) return;
      setGamesTotal((value) =>
        Number.isFinite(data.total) ? data.total : value,
      );
      setGames((current) => {
        const existing = current.findIndex((entry) => entry.id === game.id);
        if (existing >= 0) {
          const previous = current[existing];
          if (
            previous.cover === game.cover &&
            previous.cover_http === game.cover_http &&
            previous.background === game.background &&
            previous.background_http === game.background_http
          ) {
            return current;
          }
          const next = current.slice();
          next[existing] = { ...previous, ...game };
          return next;
        }
        if (index === current.length) return [...current, game];
        return current;
      });
    },
    [platformFilter],
  );

  const loadCatalog = useCallback(async () => {
    setCatalogSearchView(null);
    const data = await api.store(0, GAMES_PAGE_SIZE);
    const items = data.items || [];
    setCatalog(items);
    setCatalogTotal(
      Number.isFinite(data.total) ? data.total : items.length,
    );
    setCatalogIndex((index) =>
      clamp(index, 0, Math.max(0, items.length - 1)),
    );
    prevStatus.current = new Map(
      items.map((item) => [item.id, item.status]),
    );
  }, []);

  const loadMoreCatalog = useCallback(async () => {
    if (catalogLoading.current) return;
    const offset = catalog.length;
    if (offset >= catalogTotal || offset === 0) return;
    catalogLoading.current = true;
    try {
      const data = await api.store(offset, GAMES_PAGE_SIZE);
      setCatalogTotal((value) =>
        Number.isFinite(data.total) ? data.total : value,
      );
      setCatalog((current) => {
        if (current.length !== offset) return current;
        const seen = new Set(current.map((item) => item.id));
        const appended = (data.items || []).filter(
          (item) => !seen.has(item.id),
        );
        return appended.length ? [...current, ...appended] : current;
      });
    } catch {
      /* the catalog keeps the current page */
    } finally {
      catalogLoading.current = false;
    }
  }, [catalog.length, catalogTotal]);

  useEffect(() => {
    let alive = true;
    const generation = ++libraryGeneration.current;
    (async () => {
      try {
        const [gamesData, settingsData, stateData] = await Promise.all([
          api.games(0, GAMES_PAGE_SIZE, "all"),
          api.settings(),
          api.state(),
        ]);
        if (!alive || generation !== libraryGeneration.current) return;
        const items = gamesData.games || [];
        setGames(items);
        setGamesTotal(
          Number.isFinite(gamesData.total) ? gamesData.total : items.length,
        );
        setDirs(gamesData.dirs || []);
        if (gamesData.library_dirs) setPlatformDirs(gamesData.library_dirs);
        setSettings(settingsData);
        setRunning(stateData.running ? stateData.title : null);
        setRunningPlatform(stateData.platform || null);
        prevRunning.current = !!stateData.running;
      } catch (error) {
        if (alive) showToast(error.message);
      } finally {
        if (alive) setBootDataReady(true);
      }
    })();

    // Catalog, runners and sources are not required to dismiss the loading
    // screen. They can be slow with large manifests, so load them in parallel
    // and let the UI become interactive immediately.
    api.store(0, GAMES_PAGE_SIZE)
      .then((storeData) => {
        if (!alive) return;
        const items = storeData.items || [];
        setCatalog(items);
        setCatalogTotal(
          Number.isFinite(storeData.total) ? storeData.total : items.length,
        );
        prevStatus.current = new Map(
          items.map((item) => [item.id, item.status]),
        );
      })
      .catch(() => {});

    api.runners()
      .then((runnersData) => {
        if (alive) setRunnerConfig(runnersData || { runners: [], path: "" });
      })
      .catch(() => {});

    api.sources()
      .then((sourcesData) => {
        if (!alive) return;
        setSources(sourcesData.sources || []);
        setSourcesPath(sourcesData.path || "");
      })
      .catch(() => {});

    api.sourceDownloads()
      .then((data) => {
        if (alive) setSourceDownloads(data.downloads || {});
      })
      .catch(() => {});

    return () => {
      alive = false;
    };
  }, [showToast]);

  useEffect(() => {
    if (games.length === 0 || games.length >= gamesTotal) return undefined;
    const generation = libraryGeneration.current;
    const offset = games.length;
    let cancelled = false;
    (async () => {
      try {
        const data = await api.games(offset, GAMES_PAGE_SIZE, platformFilter);
        if (cancelled || generation !== libraryGeneration.current) return;
        setGamesTotal((value) =>
          Number.isFinite(data.total) ? data.total : value,
        );
        if (data.dirs?.length) setDirs(data.dirs);
        if (data.library_dirs) setPlatformDirs(data.library_dirs);
        setGames((current) => {
          if (current.length !== offset) return current;
          const seen = new Set(current.map((game) => game.id));
          const appended = (data.games || []).filter(
            (game) => !seen.has(game.id),
          );
          return appended.length ? [...current, ...appended] : current;
        });
      } catch {
        /* leftover pages retry after the next library revision */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [games.length, gamesTotal, libraryRevision, platformFilter]);

  useEffect(() => {
    if (tab !== "catalog") return;
    if (catalogSearchView || searchOpen) return;
    if (catalog.length === 0 || catalog.length >= catalogTotal) return;
    if (catalogIndex < catalog.length - 6) return;
    loadMoreCatalog();
  }, [
    tab,
    catalog.length,
    catalogTotal,
    catalogIndex,
    catalogSearchView,
    searchOpen,
    loadMoreCatalog,
  ]);

  useEffect(() => {
    const id = window.setTimeout(() => setBootMinElapsed(true), 450);
    return () => window.clearTimeout(id);
  }, []);

  useEffect(() => {
    if (bootPhase !== "loading" || !bootMinElapsed || !bootDataReady) return;
    setBootPhase("leaving");
  }, [bootPhase, bootMinElapsed, bootDataReady]);

  useEffect(() => {
    if (bootPhase !== "leaving") return undefined;
    const id = window.setTimeout(() => setBootPhase("ready"), 300);
    return () => window.clearTimeout(id);
  }, [bootPhase]);

  useEffect(() => {
    if (tab === "storage") {
      document.title = "Хранилище — Orbita";
    } else if (tab === "settings") {
      document.title = "Настройки — Orbita";
    } else {
      document.title = activeItem?.title
        ? `${displayTitle(activeItem.title)} — Orbita`
        : "Orbita";
    }
  }, [tab, activeItem?.title]);

  const coverTarget =
    tab === "catalog"
      ? selectedItem?.game_id
        ? {
            id: selectedItem.game_id,
            cover: selectedItem.cover,
            platform: "nes",
          }
        : null
      : selectedGame
        ? {
            id: selectedGame.id,
            cover: selectedGame.cover,
            platform: selectedGame.platform,
            unverified: selectedGame.unverified,
            remote: selectedGame.remote,
          }
        : null;
  const coverMissing =
    !!coverTarget &&
    !coverTarget.cover &&
    coverTarget.platform === "nes" &&
    !coverTarget.unverified &&
    !coverTarget.remote;
  const coverGameIndex = coverTarget
    ? displayGames.findIndex((game) => game.id === coverTarget.id)
    : -1;

  useEffect(() => {
    if (!coverMissing || !coverTarget) return;
    api.requestCover(coverTarget.id).catch(() => {});
  }, [coverMissing, coverTarget?.id]);

  useEffect(() => {
    if (!coverMissing || coverGameIndex < 0) return undefined;
    let attempts = 0;
    const id = setInterval(async () => {
      attempts += 1;
      try {
        await refreshGameAt(coverGameIndex);
      } catch {
        /* ignore transient errors */
      }
      if (attempts >= 20) clearInterval(id);
    }, 900);
    return () => clearInterval(id);
  }, [coverMissing, coverGameIndex, refreshGameAt]);

  const sourceDownloadActive = Object.values(sourceDownloads).some(
    (download) => download.status === "downloading",
  );

  useEffect(() => {
    if (!sourceDownloadActive) return undefined;
    let alive = true;
    const id = setInterval(async () => {
      try {
        const data = await api.sourceDownloads();
        if (!alive) return;
        const next = data.downloads || {};
        const newlyInstalled = [];
        for (const [gameId, status] of Object.entries(next)) {
          if (
            status.status === "installed" &&
            !notifiedInstalled.current.has(gameId)
          ) {
            notifiedInstalled.current.add(gameId);
            newlyInstalled.push(gameId);
          }
        }
        setSourceDownloads((current) => ({ ...current, ...next }));
        if (newlyInstalled.length) {
          await loadGames();
          showToast("Игра скачана");
        }
      } catch {
        /* keep the last known download state */
      }
    }, 700);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [sourceDownloadActive, loadGames, showToast]);

  const downloading = catalog.some((item) => item.status === "downloading");

  useEffect(() => {
    if (!downloading) return undefined;
    let alive = true;
    const id = setInterval(async () => {
      try {
        const data = await api.store(0, GAMES_PAGE_SIZE);
        if (!alive) return;
        const items = data.items || [];
        const finished = items.some(
          (item) =>
            item.status === "installed" &&
            prevStatus.current.get(item.id) === "downloading",
        );
        setCatalog((current) => {
          const updates = new Map(items.map((item) => [item.id, item]));
          let changed = false;
          const next = current.map((item) => {
            const updated = updates.get(item.id);
            if (!updated) return item;
            if (
              item.status === updated.status &&
              item.progress === updated.progress &&
              item.installed === updated.installed
            ) {
              return item;
            }
            changed = true;
            return { ...item, ...updated };
          });
          return changed ? next : current;
        });
        prevStatus.current = new Map(items.map((item) => [item.id, item.status]));
        if (finished) {
          await loadGames();
          showToast("Игра добавлена в библиотеку");
        }
      } catch {
        /* the UI keeps the last known state */
      }
    }, 420);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [downloading, loadGames, showToast]);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const state = await api.state();
        if (!alive) return;
        setRunning(state.running ? state.title : null);
        setRunningPlatform(state.platform || null);
        if (prevRunning.current && !state.running) {
          window.focus();
          try {
            await api.refresh();
          } catch {
            /* rescan is best-effort */
          }
          await loadGames(platformFilter);
          showToast("Игра завершена");
        }
        prevRunning.current = !!state.running;
      } catch {
        /* ignore transient errors */
      }
    };
    tick();
    const id = setInterval(tick, running ? 700 : 1400);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [running, platformFilter, loadGames, showToast]);

  const moveSelection = useCallback(
    (delta) => {
      if (tab === "games" && games.length) {
        setGameIndex((index) => clamp(index + delta, 0, games.length - 1));
      }
      if (tab === "catalog" && displayCatalog.length) {
        setCatalogIndex((index) =>
          clamp(index + delta, 0, displayCatalog.length - 1),
        );
      }
    },
    [tab, games.length, displayCatalog.length],
  );

  const selectIndex = useCallback(
    (index) => {
      if (tab === "games") {
        setGameIndex(clamp(index, 0, Math.max(0, games.length - 1)));
      }
      if (tab === "catalog") {
        setCatalogIndex(
          clamp(index, 0, Math.max(0, displayCatalog.length - 1)),
        );
      }
    },
    [tab, games.length, displayCatalog.length],
  );

  const openSearch = useCallback(() => {
    setMenuOpen(false);
    setQuery("");
    setSearchIndex(0);
    setCatalogSearch(null);
    setSearchLoading(false);
    if (catalogSearchViewRef.current) {
      catalogSearchViewRef.current = null;
      setCatalogSearchView(null);
      setCatalogIndex(0);
    }
    setSearchOpen(true);
  }, []);

  const closeSearch = useCallback(() => {
    setSearchOpen(false);
    setQuery("");
    setSearchIndex(0);
    setCatalogSearch(null);
    setSearchLoading(false);
  }, []);

  const changeQuery = useCallback((value) => {
    setQuery(value);
    setSearchIndex(0);
  }, []);

  const moveSearchIndex = useCallback(
    (delta) => {
      setSearchIndex((current) =>
        clamp(current + delta, 0, Math.max(0, searchResults.length - 1)),
      );
    },
    [searchResults.length],
  );

  const selectSearchResult = useCallback(
    (index = searchIndex) => {
      const result = searchResults[index];
      if (!result) return;
      if (searchScope === "catalog") {
        if (catalogServerReady) {
          // Keep the server result set as the active carousel so the chosen
          // game from deep in the manifest is immediately visible.
          setCatalogSearchView({
            items: catalogServerResults,
            total: catalogServerTotal,
            query: catalogQuery,
          });
          setCatalogIndex(index);
        } else {
          setCatalogIndex(result.sourceIndex);
        }
      } else {
        setGameIndex(result.sourceIndex);
        if (tab === "settings" || tab === "storage") setTab("games");
      }
      closeSearch();
    },
    [
      searchResults,
      searchIndex,
      searchScope,
      tab,
      closeSearch,
      catalogServerReady,
      catalogServerResults,
      catalogServerTotal,
      catalogQuery,
    ],
  );

  const toggleSearch = useCallback(() => {
    if (searchOpen) {
      closeSearch();
    } else {
      openSearch();
    }
  }, [searchOpen, closeSearch, openSearch]);

  const cycleTab = useCallback((delta) => {
    setTab((current) => {
      const index = TABS.findIndex((item) => item.id === current);
      return TABS[(index + delta + TABS.length) % TABS.length].id;
    });
    setMenuOpen(false);
  }, []);

  const copyMagnet = useCallback(
    async (game) => {
      const link = sourceLink(game);
      if (!link) {
        showToast("У этой игры нет ссылки для скачивания");
        return;
      }
      const copied = await copyToClipboard(link);
      showToast(
        copied
          ? game.magnet
            ? "Magnet-ссылка скопирована"
            : "Ссылка скопирована"
          : "Не удалось скопировать ссылку",
      );
    },
    [showToast],
  );

  const launch = useCallback(
    async (game) => {
      if (!game || busy) return;
      if (game.unverified) {
        showToast("Игра помечена unverified и пока не запускается");
        return;
      }
      if (running) {
        showToast("Игра уже запущена");
        return;
      }
      setBusy(true);
      try {
        const result = await api.launch(game);
        setRunning(result.title || game.title);
        setRunningPlatform(result.platform || game.platform || null);
        prevRunning.current = true;
        const launchMessage = `Запускаем ${displayTitle(game.title)} · ${platformLabel(
          result.platform || game.platform,
        )}`;
        showToast(
          result.warning ? `${launchMessage}. ${result.warning}` : launchMessage,
        );
      } catch (error) {
        showToast(error.message);
      } finally {
        setBusy(false);
      }
    },
    [busy, running, showToast],
  );

  const download = useCallback(
    async (item) => {
      if (!item || busy) return;
      setBusy(true);
      try {
        await api.download(item.id);
        prevStatus.current.set(item.id, "downloading");
        setCatalog((items) =>
          items.map((entry) =>
            entry.id === item.id
              ? { ...entry, status: "downloading", progress: 0 }
              : entry,
          ),
        );
        showToast("Загрузка началась");
      } catch (error) {
        showToast(error.message);
      } finally {
        setBusy(false);
      }
    },
    [busy, showToast],
  );

  const startSourceDownload = useCallback(
    async (item) => {
      if (!item?.id) return;
      const resuming = item.status === "paused";
      try {
        await api.startSourceDownload(item.id);
        setSourceDownloads((current) => {
          const previous = current[item.id];
          return {
            ...current,
            [item.id]: {
              ...(resuming && previous ? previous : { received: 0, total: 0 }),
              status: "downloading",
            },
          };
        });
        showToast(
          resuming
            ? "Загрузка продолжается"
            : item.torrent
              ? "Торрент-загрузка началась"
              : "Загрузка началась",
        );
      } catch (error) {
        showToast(error.message);
      }
    },
    [showToast],
  );

  const cancelSourceDownload = useCallback(
    async (item) => {
      if (!item?.id) return;
      try {
        await api.cancelSourceDownload(item.id);
        const paused = {
          ...(sourceDownloads[item.id] || {}),
          status: "paused",
          received: sourceDownloads[item.id]?.received || 0,
          total: sourceDownloads[item.id]?.total || 0,
        };
        setSourceDownloads((current) => ({
          ...current,
          [item.id]: paused,
        }));
        try {
          const data = await api.sourceDownloads();
          const server = data.downloads?.[item.id];
          if (server?.status === "paused") {
            setSourceDownloads((current) => ({
              ...current,
              [item.id]: { ...current[item.id], ...server },
            }));
          }
        } catch {
          /* the local paused state is still valid */
        }
        showToast("Загрузка приостановлена, прогресс сохранён");
      } catch (error) {
        showToast(error.message);
      }
    },
    [showToast, sourceDownloads],
  );

  const activateSource = useCallback(
    (item) => {
      if (!item) return;
      if (item.status === "installed") {
        if (item.game_id || item.file) {
          launch({
            id: item.game_id,
            file: item.file,
            platform: item.platform || "pc",
            title: item.title,
          });
        } else {
          showToast("Скачанная игра не найдена — обнови каталог");
        }
        return;
      }
      if (item.status === "downloading") return;
      if (item.downloadable) {
        startSourceDownload(item);
      } else {
        copyMagnet(item);
      }
    },
    [launch, startSourceDownload, copyMagnet, showToast],
  );

  const confirm = useCallback(() => {
    if (menuOpen || addOpen || running) return;
    if (tab === "games") {
      if (selectedGame?.remote) {
        activateSource(selectedGame);
      } else {
        launch(selectedGame);
      }
      return;
    }
    if (tab === "catalog" && selectedItem) {
      if (selectedItem.remote) {
        activateSource(selectedItem);
        return;
      }
      if (selectedItem.status === "installed") {
        if (selectedItem.game_id || selectedItem.file) {
          launch({
            id: selectedItem.game_id,
            file: selectedItem.file,
            platform: selectedItem.platform || "nes",
            title: selectedItem.title,
          });
        } else {
          showToast("ROM не найден — скачай игру заново");
        }
      } else if (selectedItem.status !== "downloading") {
        download(selectedItem);
      }
    }
  }, [
    menuOpen,
    addOpen,
    running,
    tab,
    selectedGame,
    selectedItem,
    launch,
    download,
    activateSource,
    showToast,
  ]);

  const quit = useCallback(() => {
    if (running) {
      showToast("Сначала закрой запущенную игру");
      return;
    }
    api.quit();
    window.setTimeout(() => window.close(), 120);
  }, [running, showToast]);

  const back = useCallback(() => {
    if (addOpen) {
      setAddOpen(false);
      return;
    }
    if (menuOpen) {
      setMenuOpen(false);
      return;
    }
    if (tab !== "games") {
      setTab("games");
      return;
    }
    quit();
  }, [addOpen, menuOpen, tab, quit]);

  const toggleSetting = useCallback(
    async (key, value) => {
      const next = { ...settings, [key]: value };
      setSettings(next);
      try {
        await api.saveSettings({ [key]: value });
      } catch (error) {
        showToast(error.message);
      }
    },
    [settings, showToast],
  );

  const changePlatform = useCallback(
    async (value) => {
      if (value === platformFilter || running) return;
      const previous = platformFilter;
      setPlatformFilter(value);
      try {
        await loadGames(value);
      } catch (error) {
        setPlatformFilter(previous);
        showToast(error.message);
      }
    },
    [platformFilter, running, loadGames, showToast],
  );

  const saveRunners = useCallback(async (nextRunners) => {
    const result = await api.saveRunners(nextRunners);
    setRunnerConfig({
      runners: result.runners || [],
      path: result.path || "",
    });
    return result;
  }, []);

  const applySourcesResult = useCallback((result) => {
    setSources(result.sources || []);
    if (result.path) setSourcesPath(result.path);
  }, []);

  const addSource = useCallback(
    async (url) => {
      const result = await api.addSource(url);
      applySourcesResult(result);
      await loadCatalog();
      showToast("Источник добавлен");
      return result;
    },
    [applySourcesResult, loadCatalog, showToast],
  );

  const toggleSource = useCallback(
    async (id, enabled) => {
      const result = await api.toggleSource(id, enabled);
      applySourcesResult(result);
      await loadCatalog();
      showToast(enabled ? "Источник включён" : "Источник выключен");
      return result;
    },
    [applySourcesResult, loadCatalog, showToast],
  );

  const refreshSource = useCallback(
    async (id) => {
      const result = await api.refreshSource(id);
      applySourcesResult(result);
      await loadCatalog();
      showToast("Источник обновлён");
      return result;
    },
    [applySourcesResult, loadCatalog, showToast],
  );

  const removeSource = useCallback(
    async (id) => {
      const result = await api.removeSource(id);
      applySourcesResult(result);
      await loadCatalog();
      showToast("Источник удалён");
      return result;
    },
    [applySourcesResult, loadCatalog, showToast],
  );

  const addLegalSource = useCallback(async () => {
    const result = await api.addLegalSource();
    applySourcesResult(result);
    await loadCatalog();
    showToast("Бесплатный PC-источник добавлен");
    return result;
  }, [applySourcesResult, loadCatalog, showToast]);

  const addManualGame = useCallback(
    async (game) => {
      const result = await api.addGame(game);
      const added = result.game;
      const platform = added?.platform || game.platform;
      setAddOpen(false);
      setPlatformFilter(platform);
      const data = await loadGames(platform);
      const index = (data.games || []).findIndex(
        (entry) => entry.id === added?.id,
      );
      if (index >= 0) setGameIndex(index);
      setTab("games");
      showToast("Игра добавлена в библиотеку");
    },
    [loadGames, showToast],
  );

  const removeManualGame = useCallback(async () => {
    if (!selectedGame?.manual) return;
    setMenuOpen(false);
    try {
      await api.removeGame(selectedGame.id);
      await loadGames(platformFilter);
      showToast("Удалено из библиотеки");
    } catch (error) {
      showToast(error.message);
    }
  }, [selectedGame, platformFilter, loadGames, showToast]);

  const connected = useGamepad(
    {
      onPrev: () => {
        if (!menuOpen && !searchOpen && !addOpen) moveSelection(-1);
      },
      onNext: () => {
        if (!menuOpen && !searchOpen && !addOpen) moveSelection(1);
      },
      onTabPrev: () => {
        if (!searchOpen && !addOpen) cycleTab(-1);
      },
      onTabNext: () => {
        if (!searchOpen && !addOpen) cycleTab(1);
      },
      onConfirm: () => {
        if (searchOpen) {
          selectSearchResult();
        } else if (!addOpen) {
          confirm();
        }
      },
      onBack: () => {
        if (addOpen) {
          setAddOpen(false);
        } else if (searchOpen) {
          closeSearch();
        } else {
          back();
        }
      },
      onMenu: () => {
        if (!searchOpen && !addOpen) setMenuOpen((value) => !value);
      },
      onSearch: () => {
        if (!addOpen) toggleSearch();
      },
      onUp: () => {
        if (addOpen) return;
        if (searchOpen) {
          moveSearchIndex(-1);
        } else if (!menuOpen) {
          cycleTab(-1);
        }
      },
      onDown: () => {
        if (addOpen) return;
        if (searchOpen) {
          moveSearchIndex(1);
        } else if (!menuOpen) {
          cycleTab(1);
        }
      },
    },
    padEnabled && !running,
  );

  useEffect(() => {
    const onKey = (event) => {
      if (running) return;
      if (addOpen) {
        if (event.key === "Escape") {
          event.preventDefault();
          setAddOpen(false);
        }
        return;
      }
      const target = event.target;
      const editable =
        target instanceof HTMLElement &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable);
      if (editable) return;
      if (
        (event.ctrlKey || event.metaKey) &&
        !event.altKey &&
        (event.key.toLowerCase() === "k" || event.code === "KeyK")
      ) {
        event.preventDefault();
        if (!event.repeat) openSearch();
        return;
      }
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      if (searchOpen) {
        if (event.key === "Escape") {
          event.preventDefault();
          closeSearch();
        }
        return;
      }
      if (event.key === "/" && !event.repeat) {
        event.preventDefault();
        openSearch();
        return;
      }
      if (event.key === "Tab") {
        event.preventDefault();
        cycleTab(event.shiftKey ? -1 : 1);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        back();
        return;
      }
      if (tab === "settings" || tab === "storage") return;
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        if (menuOpen) setMenuOpen(false);
        moveSelection(-1);
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        if (menuOpen) setMenuOpen(false);
        moveSelection(1);
      } else if (event.key === "Enter" && !event.repeat) {
        event.preventDefault();
        confirm();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    running,
    addOpen,
    tab,
    menuOpen,
    searchOpen,
    openSearch,
    closeSearch,
    cycleTab,
    back,
    moveSelection,
    confirm,
  ]);

  const refresh = useCallback(async () => {
    setMenuOpen(false);
    try {
      if (tab === "catalog") {
        await loadCatalog();
        showToast("Каталог обновлён");
      } else {
        await loadGames();
        showToast("Библиотека обновлена");
      }
    } catch (error) {
      showToast(error.message);
    }
  }, [tab, loadCatalog, loadGames, showToast]);

  const catalogAction = (() => {
    if (!selectedItem) return null;
    if (selectedItem.remote) {
      if (selectedItem.status === "downloading") {
        return {
          label:
            selectedItem.progress > 0
              ? `Загрузка ${Math.round(selectedItem.progress * 100)}%`
              : "Скачивается…",
          disabled: true,
          icon: <DownloadIcon />,
        };
      }
      if (selectedItem.status === "paused") {
        return {
          label: "Продолжить",
          disabled: false,
          icon: <PlayIcon />,
          action: () => activateSource(selectedItem),
        };
      }
      if (selectedItem.status === "installed") {
        return {
          label: running
            ? "Игра запущена"
            : selectedItem.installer
              ? "Установить"
              : "Играть",
          disabled: !!running,
          icon: selectedItem.installer ? <DownloadIcon /> : <PlayIcon />,
          action: () => activateSource(selectedItem),
        };
      }
      if (selectedItem.status === "failed") {
        return {
          label: "Повторить",
          disabled: false,
          icon: <DownloadIcon />,
          action: () => activateSource(selectedItem),
        };
      }
      const link = sourceLink(selectedItem);
      return {
        label: selectedItem.downloadable
          ? "Скачать"
          : link
            ? "Ссылка"
            : "Нет ссылки",
        disabled: !selectedItem.downloadable && !link,
        icon: <DownloadIcon />,
        action: () => activateSource(selectedItem),
      };
    }
    if (selectedItem.status === undefined) {
      if (selectedItem.incomplete) {
        return {
          label: "Загрузка не завершена",
          disabled: true,
          icon: <DownloadIcon />,
        };
      }
      return {
        label: running
          ? "Игра запущена"
          : selectedItem.installer
            ? "Установить"
            : "Играть",
        disabled: !!running,
        icon: selectedItem.installer ? <DownloadIcon /> : <PlayIcon />,
        action: () =>
          launch({
            id: selectedItem.id,
            file: selectedItem.file,
            platform: selectedItem.platform || "pc",
            title: selectedItem.title,
          }),
      };
    }
    if (selectedItem.status === "downloading") {
      return {
        label: `Загрузка ${Math.round(selectedItem.progress * 100)}%`,
        disabled: true,
        icon: <DownloadIcon />,
      };
    }
    if (selectedItem.status === "installed") {
      return {
        label: running ? "Игра запущена" : "Играть",
        disabled: !!running,
        icon: <PlayIcon />,
        action: () => {
          if (selectedItem.game_id || selectedItem.file) {
            launch({
              id: selectedItem.game_id,
              file: selectedItem.file,
              platform: selectedItem.platform || "nes",
              title: selectedItem.title,
            });
          } else {
            showToast("ROM не найден — скачай игру заново");
          }
        },
      };
    }
    return {
      label: selectedItem.status === "failed" ? "Повторить" : "Скачать",
      disabled: false,
      icon: <DownloadIcon />,
      action: () => download(selectedItem),
    };
  })();

  const activeProgressItem = tab === "catalog" ? selectedItem : selectedGame;

  return (
    <div className="app">
      <div
        className={`app-content ${
          bootPhase === "loading" ? "" : "is-visible"
        }`}
      >
      <Ambient url={ambientUrl} title={ambientTitle} />
      <TopBar
        tab={tab}
        onTab={(value) => {
          setTab(value);
          setMenuOpen(false);
        }}
        connected={connected}
        clock={clock}
        onSearch={openSearch}
        platform={platformFilter}
        onPlatform={changePlatform}
        running={running}
      />

      {tab === "storage" ? (
        <StorageTab onChanged={() => loadGames()} />
      ) : tab === "settings" ? (
        <Settings
          settings={settings}
          dirs={dirs}
          platformDirs={platformDirs}
          connected={connected}
          onToggle={toggleSetting}
          runnerConfig={runnerConfig}
          onSaveRunners={saveRunners}
          onAddGame={() => setAddOpen(true)}
          showToast={showToast}
          sources={sources}
          sourcesPath={sourcesPath}
          onAddSource={addSource}
          onToggleSource={toggleSource}
          onRefreshSource={refreshSource}
          onRemoveSource={removeSource}
          onAddLegalSource={addLegalSource}
        />
      ) : (
        <>
          <Carousel
            items={tab === "games" ? displayGames : displayCatalog}
            selected={tab === "games" ? gameIndex : catalogIndex}
            onSelect={selectIndex}
            onActivate={confirm}
            catalog={tab === "catalog"}
          />

          <section className="hero">
            {activeItem ? (
              <>
                <div
                  className="hero-copy"
                  key={`${tab}-${activeItem.id || "item"}`}
                >
                  <div className="hero-platforms">
                    <span
                      className={`platform-badge platform-${activeItem.platform || "nes"}`}
                    >
                      {platformLabel(activeItem.platform)}
                    </span>
                    {activeItem.unverified ? (
                      <span className="platform-warning">unverified</span>
                    ) : null}
                    {activeItem.launch_flags?.length ? (
                      <span
                        className="platform-warning exe-warning"
                        title={activeItem.launch_flags.join(" · ")}
                      >
                        exe: {activeItem.launch_flags[0]}
                      </span>
                    ) : null}
                  </div>
                  <h1>{displayTitle(activeItem.title)}</h1>
                  <p className="meta">{platformMeta(activeItem, tab)}</p>
                </div>
                <div className="actions">
                  {tab === "games" ? (
                    selectedGame?.remote ? (
                      <Cta
                        onClick={() => activateSource(selectedGame)}
                        disabled={
                          busy ||
                          (!selectedGame.downloadable &&
                            !sourceLink(selectedGame)) ||
                          selectedGame.status === "downloading" ||
                          (selectedGame.status === "installed" && !!running)
                        }
                        icon={
                          selectedGame.status === "installed" ||
                          selectedGame.status === "paused" ? (
                            <PlayIcon />
                          ) : (
                            <DownloadIcon />
                          )
                        }
                      >
                        {selectedGame.status === "downloading"
                          ? selectedGame.progress > 0
                            ? `Загрузка ${Math.round(
                                selectedGame.progress * 100,
                              )}%`
                            : "Скачивается…"
                          : selectedGame.status === "paused"
                            ? "Продолжить"
                            : selectedGame.status === "installed"
                              ? running
                                ? "Игра запущена"
                                : "Играть"
                              : sourceLink(selectedGame)
                                ? "Скачать"
                                : "Нет ссылки"}
                      </Cta>
                    ) : (
                      <Cta
                        onClick={() => launch(selectedGame)}
                        disabled={
                          !!running ||
                          busy ||
                          !!selectedGame?.unverified ||
                          !!selectedGame?.incomplete
                        }
                        icon={
                          selectedGame?.installer ? (
                            <DownloadIcon />
                          ) : (
                            <PlayIcon />
                          )
                        }
                      >
                        {selectedGame?.incomplete
                          ? "Загрузка не завершена"
                          : selectedGame?.installer
                            ? running
                              ? "Установщик запущен"
                              : "Установить"
                            : selectedGame?.unverified
                              ? "Не поддерживается"
                              : running
                                ? `Игра запущена${
                                    runningPlatform
                                      ? ` · ${platformLabel(runningPlatform)}`
                                      : ""
                                  }`
                                : "Играть"}
                      </Cta>
                    )
                  ) : catalogAction ? (
                    <Cta
                      onClick={catalogAction.action}
                      disabled={catalogAction.disabled || busy}
                      icon={catalogAction.icon}
                    >
                      {catalogAction.label}
                    </Cta>
                  ) : null}
                  {activeItem.remote &&
                  activeItem.torrent &&
                  activeItem.status === "downloading" ? (
                    <button
                      type="button"
                      className="cta glass download-cancel"
                      aria-label="Отменить загрузку"
                      onClick={() => cancelSourceDownload(activeItem)}
                    >
                      <span>Отменить</span>
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className={`circle-button ${menuOpen ? "is-open" : ""}`}
                    aria-label="Дополнительно"
                    onClick={() => setMenuOpen((value) => !value)}
                  >
                    <EllipsisIcon />
                  </button>
                  {activeProgressItem?.status === "downloading" ||
                  activeProgressItem?.status === "paused" ? (
                    <span
                      className={`download-line ${activeProgressItem.status}`}
                    >
                      <i
                        style={{
                          width: `${Math.round(
                            (activeProgressItem.progress || 0) * 100,
                          )}%`,
                        }}
                      />
                    </span>
                  ) : null}
                </div>
              </>
            ) : (
              <>
                <div className="hero-copy" key="empty">
                  <h1>
                    {platformFilter === "all"
                      ? "Игр пока нет"
                      : `Нет игр · ${platformLabel(platformFilter)}`}
                  </h1>
                  <p className="meta">
                    NES: roms/nes · PS4: roms/ps4 · PC: games/pc — или добавь
                    игру вручную
                  </p>
                </div>
                <div className="actions">
                  <Cta onClick={() => setAddOpen(true)} icon={<PlusIcon />}>
                    Добавить игру
                  </Cta>
                  <Cta glass onClick={refresh} icon={<RefreshIcon />}>
                    Обновить
                  </Cta>
                </div>
              </>
            )}
          </section>
        </>
      )}

      {menuOpen ? (
        <Menu
          tab={tab}
          item={selectedItem}
          game={selectedGame}
          running={running}
          onClose={() => setMenuOpen(false)}
          onRefresh={refresh}
          onAdd={() => {
            setMenuOpen(false);
            setAddOpen(true);
          }}
          onRemove={removeManualGame}
          onCatalog={() => {
            setTab("catalog");
            setMenuOpen(false);
          }}
          onQuit={quit}
        />
      ) : null}

      {addOpen ? (
        <AddGameModal
          onClose={() => setAddOpen(false)}
          onSubmit={addManualGame}
        />
      ) : null}

      {searchOpen ? (
        <SearchOverlay
          scope={searchScope}
          query={query}
          onQuery={changeQuery}
          results={searchResults}
          index={searchIndex}
          total={catalogServerActive ? catalogServerTotal : 0}
          loading={catalogServerActive && searchLoading}
          onMove={moveSearchIndex}
          onHover={setSearchIndex}
          onSelect={selectSearchResult}
          onClose={closeSearch}
          inputRef={searchInputRef}
        />
      ) : null}

      {toast ? (
        <div className="toast" key={toast.id} role="status">
          {toast.text}
        </div>
      ) : null}
      </div>

      {bootPhase !== "ready" ? (
        <div
          className={`loading-screen ${
            bootPhase === "leaving" ? "is-leaving" : ""
          }`}
          role="status"
          aria-live="polite"
          aria-label="Загрузка библиотеки"
        >
          <img className="loading-logo" src={orbitaLogo} alt="" />
          <div className="loading-progress" aria-hidden="true">
            <span />
          </div>
          <div className="loading-text">Загрузка библиотеки</div>
        </div>
      ) : null}
    </div>
  );
}
