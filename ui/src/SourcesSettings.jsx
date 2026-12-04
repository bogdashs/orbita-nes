import { useRef, useState } from "react";
import { RefreshIcon } from "./icons";

function formatUpdated(value) {
  if (!value) return "ещё не обновлялся";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString("ru-RU", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function SourceToggle({ checked, disabled, onChange }) {
  return (
    <button
      type="button"
      className={`toggle ${checked ? "on" : ""}`}
      role="switch"
      aria-checked={checked}
      aria-label={checked ? "Выключить источник" : "Включить источник"}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span />
    </button>
  );
}

export default function SourcesSettings({
  sources,
  sourcesPath,
  onAdd,
  onToggle,
  onRefresh,
  onRemove,
  onAddLegal,
}) {
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const [addingLegal, setAddingLegal] = useState(false);
  const [busy, setBusy] = useState(() => new Set());
  const [confirmRemove, setConfirmRemove] = useState(null);
  const fileInput = useRef(null);

  const isBusy = (id) => busy.has(id);

  const markBusy = (id, value) => {
    setBusy((current) => {
      const next = new Set(current);
      if (value) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  const submit = async (event) => {
    event.preventDefault();
    if (adding) return;
    const value = url.trim();
    if (!value) {
      setError("Вставь ссылку или JSON-манифест источника.");
      return;
    }
    setAdding(true);
    setError("");
    try {
      await onAdd(value);
      setUrl("");
    } catch (submitError) {
      setError(submitError.message);
    } finally {
      setAdding(false);
    }
  };

  const addLegal = async () => {
    if (addingLegal) return;
    setAddingLegal(true);
    setError("");
    try {
      await onAddLegal();
    } catch (legalError) {
      setError(legalError.message);
    } finally {
      setAddingLegal(false);
    }
  };

  const loadFile = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    try {
      const text = await file.text();
      setUrl(text);
      setError("");
    } catch {
      setError("Не удалось прочитать JSON-файл.");
    }
  };

  const toggle = async (source) => {
    if (isBusy(source.id)) return;
    setError("");
    markBusy(source.id, true);
    try {
      await onToggle(source.id, !source.enabled);
    } catch (toggleError) {
      setError(toggleError.message);
    } finally {
      markBusy(source.id, false);
    }
  };

  const refresh = async (source) => {
    if (isBusy(source.id)) return;
    setError("");
    markBusy(source.id, true);
    try {
      await onRefresh(source.id);
    } catch (refreshError) {
      setError(refreshError.message);
    } finally {
      markBusy(source.id, false);
    }
  };

  const remove = async (source) => {
    if (isBusy(source.id)) return;
    if (confirmRemove !== source.id) {
      setConfirmRemove(source.id);
      return;
    }
    setError("");
    markBusy(source.id, true);
    try {
      await onRemove(source.id);
      setConfirmRemove(null);
    } catch (removeError) {
      setError(removeError.message);
    } finally {
      markBusy(source.id, false);
    }
  };

  return (
    <div className="sources-pane">
      <div className="settings-section-head">
        <h2>Источники</h2>
        <p>
          JSON-манифесты Hydra Launcher. Игры включённых источников сразу
          появляются в основной библиотеке и поиске.
        </p>
      </div>

      <div className="source-legal-row">
        <button
          type="button"
          className="glass-button"
          disabled={addingLegal}
          onClick={addLegal}
        >
          {addingLegal ? <span className="spinner" /> : <span>+</span>}
          <span>{addingLegal ? "Добавляем…" : "Бесплатный PC-источник"}</span>
        </button>
        <span className="source-legal-hint">
          Hydra JSON · open-source игры · реальная оффлайн-загрузка
        </span>
      </div>

      <form className="source-add-form" onSubmit={submit}>
        <textarea
          className="source-add-input"
          rows={3}
          value={url}
          spellCheck="false"
          autoComplete="off"
          placeholder="https://example.com/manifest.json — или вставь сюда JSON-манифест"
          aria-label="Ссылка или JSON-манифест источника"
          disabled={adding}
          onChange={(event) => setUrl(event.target.value)}
        />
        <div className="source-add-actions">
          <button type="submit" className="cta source-add-button" disabled={adding}>
            {adding ? <span className="spinner" /> : null}
            <span>{adding ? "Загружаем…" : "Добавить"}</span>
          </button>
          <button
            type="button"
            className="source-file-button"
            disabled={adding}
            onClick={() => fileInput.current?.click()}
          >
            Из JSON-файла
          </button>
          <input
            ref={fileInput}
            className="source-file-input"
            type="file"
            accept=".json,application/json"
            onChange={loadFile}
          />
        </div>
      </form>
      <p className="source-add-hint">
        Можно вставить ссылку, содержимое JSON-файла или выбрать файл с диска.
        Для локального JSON сеть не нужна.
      </p>

      {error ? (
        <p className="source-error" role="alert">
          {error}
        </p>
      ) : null}

      {sources.length ? (
        <div className="source-list">
          {sources.map((source) => {
            const pending = isBusy(source.id);
            return (
              <article
                className={`source-card ${source.enabled ? "" : "is-disabled"}`}
                key={source.id}
              >
                <div className="source-main">
                  <div className="source-title-row">
                    <h3>{source.name || "Без названия"}</h3>
                    <span className="source-count">
                      {source.games_count} игр
                    </span>
                  </div>
                  {source.url.startsWith("inline://") ? (
                    <span className="source-url source-inline">
                      JSON-манифест · сохранён локально
                    </span>
                  ) : (
                    <a
                      className="source-url"
                      href={source.url}
                      title={source.url}
                      target="_blank"
                      rel="noreferrer"
                    >
                      {source.url}
                    </a>
                  )}
                  <div className="source-meta">
                    <span>{formatUpdated(source.last_updated)}</span>
                    <span>{source.enabled ? "включён" : "выключен"}</span>
                  </div>
                </div>
                <div className="source-actions">
                  <SourceToggle
                    checked={source.enabled}
                    disabled={pending}
                    onChange={() => toggle(source)}
                  />
                  <button
                    type="button"
                    className="source-icon-button"
                    aria-label="Обновить источник"
                    title="Обновить источник"
                    disabled={pending}
                    onClick={() => refresh(source)}
                  >
                    {pending ? <span className="spinner" /> : <RefreshIcon size={16} />}
                  </button>
                  <button
                    type="button"
                    className={`source-text-button ${
                      confirmRemove === source.id ? "danger" : ""
                    }`}
                    disabled={pending}
                    onClick={() => remove(source)}
                  >
                    {confirmRemove === source.id ? "Точно?" : "Удалить"}
                  </button>
                </div>
              </article>
            );
          })}
        </div>
      ) : (
        <div className="source-empty">
          Источников пока нет. Вставь URL или JSON-манифест выше.
        </div>
      )}

      <p className="source-path">
        Конфиг: {sourcesPath || "~/.config/orbita/sources.json"}
      </p>
    </div>
  );
}
