import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, coverFor } from "./api";
import orbitaLogo from "./assets/orbita-logo.jpg";
import orbitaMark from "./assets/orbita-mark.jpg";
import {
  CheckIcon,
  DownloadIcon,
  EllipsisIcon,
  GamepadIcon,
  PlayIcon,
  PowerIcon,
  RefreshIcon,
  SearchIcon,
} from "./icons";

const TABS = [
  { id: "games", label: "Игры" },
  { id: "catalog", label: "Каталог" },
  { id: "settings", label: "Настройки" },
];

const CARD_STEP = 150;
const GAMES_PAGE_SIZE = 80;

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
      <div className="art-fallback">
        <span className="fallback-letter">{initialOf(title)}</span>
        <span className="fallback-title">{title}</span>
      </div>
      {url && !failed ? (
        <img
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
      style={
        layer.url ? { backgroundImage: `url("${layer.url}")` } : undefined
      }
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

function TopBar({ tab, onTab, connected, clock, onSearch }) {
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
  const localSelected = selected - start;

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
          transform: `translate3d(${-localSelected * CARD_STEP}px, 0, 0)`,
        }}
      >
        {visible.map((item, localIndex) => {
          const index = start + localIndex;
          const active = index === selected;
          const status = item.status;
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
              {catalog ? (
                <span className={`card-status ${status}`}>
                  {status === "installed" ? <CheckIcon /> : null}
                  {status === "downloading" ? (
                    <span className="card-progress">
                      <i style={{ width: `${Math.round(item.progress * 100)}%` }} />
                    </span>
                  ) : null}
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

function Menu({ tab, item, game, onClose, onRefresh, onCatalog, onQuit }) {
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
              {item.author} · {item.genre} · только freeware / homebrew
            </span>
          </div>
        ) : null}
        {tab === "games" && game ? (
          <div className="menu-note">
            <p>{displayTitle(game.title)}</p>
            <span>
              {game.mapper} · {game.size} · PRG {game.prg_kb}K
              {game.chr_kb === 0 ? " · CHR RAM" : ` · CHR ${game.chr_kb}K`}
            </span>
          </div>
        ) : null}
        <button type="button" className="menu-item" onClick={onRefresh}>
          <RefreshIcon />
          <span>{tab === "catalog" ? "Обновить каталог" : "Обновить библиотеку"}</span>
        </button>
        {tab === "games" ? (
          <button type="button" className="menu-item" onClick={onCatalog}>
            <DownloadIcon />
            <span>Открыть каталог</span>
          </button>
        ) : null}
        <button type="button" className="menu-item" onClick={onQuit}>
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
  onMove,
  onHover,
  onSelect,
  onClose,
  inputRef,
}) {
  const catalog = scope === "catalog";
  const placeholder = catalog ? "Поиск в каталоге" : "Поиск игр";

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
        </div>
        {results.length ? (
          <div className="search-results" role="listbox" aria-label="Результаты поиска">
            {results.map((result, rowIndex) => {
              const item = result.item;
              const meta = catalog
                ? [item.author, item.genre, item.size].filter(Boolean).join(" · ")
                : [item.mapper, item.size].filter(Boolean).join(" · ");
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
          <div className="search-empty">Ничего не найдено</div>
        )}
      </div>
    </div>
  );
}

function Settings({ settings, dirs, connected, onToggle }) {
  return (
    <section className="settings">
      <h1>Настройки</h1>
      <div className="settings-list">
        <div className="setting-row">
          <div>
            <div className="setting-title">Звук</div>
            <div className="setting-sub">Выключить звук эмулятора</div>
          </div>
          <button
            type="button"
            className={`toggle ${settings.mute ? "on" : ""}`}
            role="switch"
            aria-checked={settings.mute}
            aria-label="Выключить звук"
            onClick={() => onToggle("mute", !settings.mute)}
          >
            <span />
          </button>
        </div>
        <div className="setting-row">
          <div>
            <div className="setting-title">Полный экран</div>
            <div className="setting-sub">Запускать игру в полноэкранном режиме</div>
          </div>
          <button
            type="button"
            className={`toggle ${settings.fullscreen ? "on" : ""}`}
            role="switch"
            aria-checked={settings.fullscreen}
            aria-label="Полный экран"
            onClick={() => onToggle("fullscreen", !settings.fullscreen)}
          >
            <span />
          </button>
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
            <div className="setting-title">Папки ROM</div>
            <div className="setting-sub ellipsis">
              {dirs.length ? dirs.join("  ·  ") : "roms/"}
            </div>
          </div>
        </div>
        <div className="setting-row">
          <div>
            <div className="setting-title">Версия</div>
            <div className="setting-sub">Orbita 0.1.0 · NES / Dendy</div>
          </div>
        </div>
      </div>
    </section>
  );
}

export default function App() {
  const [tab, setTab] = useState("games");
  const [games, setGames] = useState([]);
  const [gamesTotal, setGamesTotal] = useState(0);
  const [libraryRevision, setLibraryRevision] = useState(0);
  const [catalog, setCatalog] = useState([]);
  const [dirs, setDirs] = useState([]);
  const [gameIndex, setGameIndex] = useState(0);
  const [catalogIndex, setCatalogIndex] = useState(0);
  const [settings, setSettings] = useState({ mute: false, fullscreen: false });
  const [running, setRunning] = useState(null);
  const [bootPhase, setBootPhase] = useState("loading");
  const [bootMinElapsed, setBootMinElapsed] = useState(false);
  const [bootDataReady, setBootDataReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [toast, setToast] = useState(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [searchIndex, setSearchIndex] = useState(0);
  const clock = useClock();
  const padEnabled = !new URLSearchParams(window.location.search).has("nopad");
  const toastTimer = useRef(0);
  const prevRunning = useRef(false);
  const prevStatus = useRef(new Map());
  const searchInputRef = useRef(null);
  const libraryGeneration = useRef(0);

  const displayGames = useMemo(
    () => games.map((game) => ({ ...game, cover: coverFor(game) })),
    [games],
  );
  const selectedGame = displayGames[gameIndex] || null;
  const gameByFile = useMemo(
    () => new Map(displayGames.map((game) => [game.file, game])),
    [displayGames],
  );
  const displayCatalog = useMemo(
    () =>
      catalog.map((item) => {
        const installedGame = item.installed
          ? gameByFile.get(item.file)
          : null;
        return {
          ...item,
          cover: installedGame?.cover || coverFor(item),
        };
      }),
    [catalog, gameByFile],
  );
  const selectedItem = displayCatalog[catalogIndex] || null;
  const activeItem = tab === "catalog" ? selectedItem : selectedGame;
  const ambientUrl =
    tab === "catalog" ? selectedItem?.cover : selectedGame?.cover;
  const ambientTitle = displayTitle(activeItem?.title) || "Orbita";
  const searchScope = tab === "catalog" ? "catalog" : "games";

  const searchResults = useMemo(() => {
    if (!searchOpen) return [];
    const source = searchScope === "catalog" ? displayCatalog : displayGames;
    const needle = normalizeSearch(query.trim());
    const limit = needle ? 8 : 6;
    const matches = [];
    for (let sourceIndex = 0; sourceIndex < source.length; sourceIndex += 1) {
      const item = source[sourceIndex];
      const haystack =
        searchScope === "catalog"
          ? normalizeSearch(`${item.title || ""} ${item.author || ""} ${item.genre || ""}`)
          : normalizeSearch(`${item.title || ""} ${item.file || ""}`);
      if (!needle || haystack.includes(needle)) {
        matches.push({ item, sourceIndex });
        if (matches.length >= limit) break;
      }
    }
    return matches;
  }, [searchOpen, searchScope, displayGames, displayCatalog, query]);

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

  const loadGames = useCallback(async () => {
    const generation = ++libraryGeneration.current;
    const data = await api.games(0, GAMES_PAGE_SIZE);
    if (generation !== libraryGeneration.current) return data;
    const items = data.games || [];
    setGames(items);
    setGamesTotal(
      Number.isFinite(data.total) ? data.total : items.length,
    );
    setDirs(data.dirs || []);
    setGameIndex((index) => clamp(index, 0, Math.max(0, items.length - 1)));
    setLibraryRevision((value) => value + 1);
    return data;
  }, []);

  const refreshGameAt = useCallback(async (index) => {
    if (index < 0) return;
    const data = await api.games(index, 1);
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
          previous.cover_http === game.cover_http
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
  }, []);

  const loadCatalog = useCallback(async () => {
    const data = await api.store();
    setCatalog(data.items || []);
    setCatalogIndex((index) =>
      clamp(index, 0, Math.max(0, (data.items || []).length - 1)),
    );
    prevStatus.current = new Map(
      (data.items || []).map((item) => [item.id, item.status]),
    );
  }, []);

  useEffect(() => {
    let alive = true;
    const generation = ++libraryGeneration.current;
    (async () => {
      try {
        const [gamesData, storeData, settingsData, stateData] =
          await Promise.all([
            api.games(0, GAMES_PAGE_SIZE),
            api.store(),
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
        setCatalog(storeData.items || []);
        setSettings(settingsData);
        setRunning(stateData.running ? stateData.title : null);
        prevRunning.current = !!stateData.running;
        prevStatus.current = new Map(
          (storeData.items || []).map((item) => [item.id, item.status]),
        );
      } catch (error) {
        if (alive) showToast(error.message);
      } finally {
        if (alive) setBootDataReady(true);
      }
    })();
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
        const data = await api.games(offset, GAMES_PAGE_SIZE);
        if (cancelled || generation !== libraryGeneration.current) return;
        setGamesTotal((value) =>
          Number.isFinite(data.total) ? data.total : value,
        );
        if (data.dirs?.length) setDirs(data.dirs);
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
  }, [games.length, gamesTotal, libraryRevision]);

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
    if (tab === "settings") {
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
        ? { id: selectedItem.game_id, cover: selectedItem.cover }
        : null
      : selectedGame
        ? { id: selectedGame.id, cover: selectedGame.cover }
        : null;
  const coverMissing = !!coverTarget && !coverTarget.cover;
  const coverGameIndex = coverTarget
    ? displayGames.findIndex((game) => game.id === coverTarget.id)
    : -1;

  useEffect(() => {
    if (!coverTarget || coverTarget.cover) return;
    api.requestCover(coverTarget.id).catch(() => {});
  }, [coverTarget?.id, coverTarget?.cover]);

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

  const downloading = catalog.some((item) => item.status === "downloading");

  useEffect(() => {
    if (!downloading) return undefined;
    let alive = true;
    const id = setInterval(async () => {
      try {
        const data = await api.store();
        if (!alive) return;
        const items = data.items || [];
        const finished = items.some(
          (item) =>
            item.status === "installed" &&
            prevStatus.current.get(item.id) === "downloading",
        );
        setCatalog(items);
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
    const id = setInterval(async () => {
      try {
        const state = await api.state();
        setRunning(state.running ? state.title : null);
        if (prevRunning.current && !state.running) {
          await loadGames();
          showToast("Игра завершена");
        }
        prevRunning.current = !!state.running;
      } catch {
        /* ignore transient errors */
      }
    }, 1200);
    return () => clearInterval(id);
  }, [loadGames, showToast]);

  const moveSelection = useCallback(
    (delta) => {
      if (tab === "games" && games.length) {
        setGameIndex((index) => clamp(index + delta, 0, games.length - 1));
      }
      if (tab === "catalog" && catalog.length) {
        setCatalogIndex((index) => clamp(index + delta, 0, catalog.length - 1));
      }
    },
    [tab, games.length, catalog.length],
  );

  const selectIndex = useCallback(
    (index) => {
      if (tab === "games") {
        setGameIndex(clamp(index, 0, Math.max(0, games.length - 1)));
      }
      if (tab === "catalog") {
        setCatalogIndex(clamp(index, 0, Math.max(0, catalog.length - 1)));
      }
    },
    [tab, games.length, catalog.length],
  );

  const openSearch = useCallback(() => {
    setMenuOpen(false);
    setQuery("");
    setSearchIndex(0);
    setSearchOpen(true);
  }, []);

  const closeSearch = useCallback(() => {
    setSearchOpen(false);
    setQuery("");
    setSearchIndex(0);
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
        setCatalogIndex(result.sourceIndex);
      } else {
        setGameIndex(result.sourceIndex);
        if (tab === "settings") setTab("games");
      }
      closeSearch();
    },
    [searchResults, searchIndex, searchScope, tab, closeSearch],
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

  const launch = useCallback(
    async (game) => {
      if (!game || busy) return;
      if (running) {
        showToast("Игра уже запущена");
        return;
      }
      setBusy(true);
      try {
        const result = await api.launch(game);
        setRunning(result.title || game.title);
        prevRunning.current = true;
        showToast(`Запускаем ${displayTitle(game.title)}`);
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

  const confirm = useCallback(() => {
    if (menuOpen) return;
    if (tab === "games") {
      launch(selectedGame);
      return;
    }
    if (tab === "catalog" && selectedItem) {
      if (selectedItem.status === "installed") {
        if (selectedItem.game_id || selectedItem.file) {
          launch({
            id: selectedItem.game_id,
            file: selectedItem.file,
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
    tab,
    selectedGame,
    selectedItem,
    launch,
    download,
    showToast,
  ]);

  const quit = useCallback(() => {
    api.quit();
    window.setTimeout(() => window.close(), 120);
  }, []);

  const back = useCallback(() => {
    if (menuOpen) {
      setMenuOpen(false);
      return;
    }
    if (tab !== "games") {
      setTab("games");
      return;
    }
    quit();
  }, [menuOpen, tab, quit]);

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

  const connected = useGamepad({
    onPrev: () => {
      if (!menuOpen && !searchOpen) moveSelection(-1);
    },
    onNext: () => {
      if (!menuOpen && !searchOpen) moveSelection(1);
    },
    onTabPrev: () => {
      if (!searchOpen) cycleTab(-1);
    },
    onTabNext: () => {
      if (!searchOpen) cycleTab(1);
    },
    onConfirm: () => {
      if (searchOpen) {
        selectSearchResult();
      } else {
        confirm();
      }
    },
    onBack: () => {
      if (searchOpen) {
        closeSearch();
      } else {
        back();
      }
    },
    onMenu: () => {
      if (!searchOpen) setMenuOpen((value) => !value);
    },
    onSearch: toggleSearch,
    onUp: () => {
      if (searchOpen) {
        moveSearchIndex(-1);
      } else if (!menuOpen) {
        cycleTab(-1);
      }
    },
    onDown: () => {
      if (searchOpen) {
        moveSearchIndex(1);
      } else if (!menuOpen) {
        cycleTab(1);
      }
    },
  }, padEnabled);

  useEffect(() => {
    const onKey = (event) => {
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
      if (tab === "settings") return;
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
      />

      {tab === "settings" ? (
        <Settings
          settings={settings}
          dirs={dirs}
          connected={connected}
          onToggle={toggleSetting}
        />
      ) : (
        <>
          <Carousel
            items={tab === "games" ? displayGames : displayCatalog}
            selected={tab === "games" ? gameIndex : catalogIndex}
            onSelect={selectIndex}
            onActivate={tab === "games" ? () => launch(selectedGame) : confirm}
            catalog={tab === "catalog"}
          />

          <section className="hero" key={`${tab}-${activeItem?.id || "empty"}`}>
            {activeItem ? (
              <>
                <h1>{displayTitle(activeItem.title)}</h1>
                <p className="meta">
                  {tab === "games"
                    ? `Nintendo NES / Dendy · ${activeItem.mapper} · ${activeItem.size}`
                    : `${activeItem.author} · ${activeItem.genre} · ${activeItem.size}`}
                </p>
                <div className="actions">
                  {tab === "games" ? (
                    <Cta
                      onClick={() => launch(selectedGame)}
                      disabled={!!running || busy}
                      icon={<PlayIcon />}
                    >
                      {running ? "Игра запущена" : "Играть"}
                    </Cta>
                  ) : catalogAction ? (
                    <Cta
                      onClick={catalogAction.action}
                      disabled={catalogAction.disabled || busy}
                      icon={catalogAction.icon}
                    >
                      {catalogAction.label}
                    </Cta>
                  ) : null}
                  <button
                    type="button"
                    className="circle-button"
                    aria-label="Дополнительно"
                    onClick={() => setMenuOpen((value) => !value)}
                  >
                    <EllipsisIcon />
                  </button>
                  {tab === "catalog" && selectedItem?.status === "downloading" ? (
                    <span className="download-line">
                      <i style={{ width: `${Math.round(selectedItem.progress * 100)}%` }} />
                    </span>
                  ) : null}
                </div>
              </>
            ) : (
              <>
                <h1>Игр пока нет</h1>
                <p className="meta">Положи .nes в roms/ или укажи --library-dir</p>
                <div className="actions">
                  <Cta onClick={refresh} icon={<RefreshIcon />}>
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
          onClose={() => setMenuOpen(false)}
          onRefresh={refresh}
          onCatalog={() => {
            setTab("catalog");
            setMenuOpen(false);
          }}
          onQuit={quit}
        />
      ) : null}

      {searchOpen ? (
        <SearchOverlay
          scope={searchScope}
          query={query}
          onQuery={changeQuery}
          results={searchResults}
          index={searchIndex}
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
