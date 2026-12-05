#!/bin/sh
# Orbita PC launcher: GE-Proton + umu-launcher.
# Usage: orbita-pc.sh <game.exe> <game-dir> <title>
# ORBITA_INSTALLER=1 enables a disposable, isolated installer prefix.
set -eu

GAME="$1"
GAME_DIR="${2:-$(dirname "$GAME")}"
TITLE="${3:-Game}"
INSTALLER="${ORBITA_INSTALLER:-0}"
UMU="${ORBITA_UMU:-$HOME/.local/share/orbita/umu/umu-run}"
PROTON_ROOT="${ORBITA_PROTON_DIR:-$HOME/.local/share/Steam/steamapps/common}"

PROTON=""
if [ -n "${ORBITA_PROTON:-}" ] && [ -x "$ORBITA_PROTON/proton" ]; then
    PROTON="$ORBITA_PROTON"
fi
if [ -z "$PROTON" ]; then
    GE="$HOME/.local/share/Steam/compatibilitytools.d"
    if [ -d "$GE" ]; then
        CANDIDATE=$(find "$GE" -maxdepth 1 -type d -name 'GE-Proton*' 2>/dev/null | sort -V | tail -1)
        if [ -n "$CANDIDATE" ] && [ -x "$CANDIDATE/proton" ]; then
            PROTON="$CANDIDATE"
        fi
    fi
fi
if [ -z "$PROTON" ] && [ -x "$PROTON_ROOT/Proton - Experimental/proton" ]; then
    PROTON="$PROTON_ROOT/Proton - Experimental"
fi
if [ -z "$PROTON" ] && [ -x "$PROTON_ROOT/Proton 11.0/proton" ]; then
    PROTON="$PROTON_ROOT/Proton 11.0"
fi
if [ -z "$PROTON" ]; then
    echo "Orbita: Proton не найден в $PROTON_ROOT" >&2
    exit 1
fi

STEAM_ROOT="${STEAM_COMPAT_CLIENT_INSTALL_PATH:-$HOME/.local/share/Steam}"
if [ ! -d "$STEAM_ROOT" ]; then
    STEAM_ROOT="$HOME/.steam/steam"
fi

GAME_ID=$(printf '%s' "${ORBITA_GAME_ID:-game}" | tr -cd 'A-Za-z0-9._-')
[ -n "$GAME_ID" ] || GAME_ID=game
CACHE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/orbita"
GAMES_DIR="${ORBITA_GAMES_DIR:-$HOME/Games/pc}"
DATA_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/orbita/proton"
SLUG=$(printf '%s' "$GAME_DIR" | sha1sum | cut -c1-16)
PROTON_ID=$(printf '%s' "$(basename "$PROTON")" | tr ' /' '__' | tr -cd 'A-Za-z0-9._-')

if [ "$INSTALLER" = "1" ]; then
    # A broken setup.exe must never touch the real game prefix.
    TEMP_ROOT="$CACHE_ROOT/tmp_prefix_$GAME_ID"
    case "$TEMP_ROOT" in
        "$CACHE_ROOT"/tmp_prefix_*) ;;
        *)
            echo "Orbita: unsafe temporary prefix path: $TEMP_ROOT" >&2
            exit 1
            ;;
    esac
    rm -rf "$TEMP_ROOT"
    mkdir -p "$TEMP_ROOT"
    COMPAT_ROOT="$TEMP_ROOT"
    WINE_PREFIX="$TEMP_ROOT/pfx"
else
    COMPAT_ROOT="${ORBITA_PROTON_PREFIX:-}"
    if [ -z "$COMPAT_ROOT" ]; then
        case "$GAME_DIR" in
            */pfx/drive_c/*)
                COMPAT_ROOT="${GAME_DIR%%/pfx/drive_c/*}"
                ;;
            *)
                COMPAT_ROOT="$DATA_ROOT/$SLUG/$PROTON_ID"
                ;;
        esac
    fi
    if [ -d "$COMPAT_ROOT/drive_c" ] && [ ! -d "$COMPAT_ROOT/pfx" ]; then
        WINE_PREFIX="$COMPAT_ROOT"
    else
        WINE_PREFIX="$COMPAT_ROOT/pfx"
    fi
fi
mkdir -p "$WINE_PREFIX"

export PROTONPATH="$PROTON"
# umu treats WINEPREFIX as the compat-data root and creates pfx/ inside it,
# matching Proton's STEAM_COMPAT_DATA_PATH layout.
export WINEPREFIX="$COMPAT_ROOT"
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$STEAM_ROOT"
export STEAM_COMPAT_DATA_PATH="$COMPAT_ROOT"
export GAMEID=0
export STEAM_COMPAT_APP_ID=0
export SteamAppId=0
export SteamGameId=0

if [ "$INSTALLER" = "1" ]; then
    # FitGirl/DODI installers use multithreaded unpackers (XTool, ISDone).
    # esync/fsync and DXVK can corrupt their window/threads, so use a plain
    # GDI-compatible compatibility profile in an isolated prefix.
    export PROTON_NO_ESYNC=1
    export PROTON_NO_FSYNC=1
    export WINEDLLOVERRIDES="dxgi,d3d11,d3d10core,d3d9=b"
    export PROTON_LOG=0
    export PROTON_USE_WINED3D=1
else
    unset PROTON_NO_ESYNC PROTON_NO_FSYNC WINEDLLOVERRIDES PROTON_LOG PROTON_USE_WINED3D
    export PROTON_USE_WINED3D=0
    export DXVK_HUD="${ORBITA_DXVK_HUD:-0}"
fi

is_system_folder() {
    case "$1" in
        "common files"|"windows"|"windows nt"|"internet explorer"|"windows media player"|"windows mail"|"wine"|"wine mono"|"wine gecko"|"mono"|"gecko"|"dotnet"|"dotnetfx"|"microsoft"|"microsoft.net"|"microsoft sdks"|"microsoft visual studio"|"msbuild"|"reference assemblies"|"uninstall"|"temp"|"openal"|"directx"|"redist"|"redistributables"|"vrclient"|"openxr"|"proton_shortcuts"|"programdata"|"users"|"system volume information")
            return 0
            ;;
    esac
    return 1
}

is_system_path() {
    lower=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
    case "/$lower/" in
        */windows/*|*/windows\ nt/*|*/users/*|*/programdata/*|*/openal/*|*/directx/*|*/redist/*|*/redistributables/*|*/vrclient/*|*/openxr/*|*/proton_shortcuts/*|*/common\ files/*|*/internet\ explorer/*|*/windows\ media\ player/*|*/windows\ mail/*|*/reference\ assemblies/*|*/msbuild/*|*/uninstall/*|*/temp/*|*/dotnet/*|*/mono/*|*/gecko/*)
            return 0
            ;;
    esac
    return 1
}

is_installer_exe() {
    name=$(basename "$1" | tr '[:upper:]' '[:lower:]')
    case "$name" in
        setup*|*setup*|unins*|*unins*|*crashpad*|*crashhandler*|*crashreport*|*crashsender*|vcredist*|*vcredist*|*redist*|dxsetup*|dxwebsetup*|*oalinst*|dotnetfx*|*dotnetfx*|*ue4prereq*|*prereq*|quicksfv*|*installer*)
            return 0
            ;;
    esac
    return 1
}

# Pick the most likely game executable. Python is already required by umu;
# the shell branch keeps the wrapper usable if it is temporarily missing.
find_main_exe() {
    root="$1"
    title="${2:-$(basename "$1")}"
    if command -v python3 >/dev/null 2>&1; then
        python3 - "$root" "$title" <<'PY'
import os
import re
import sys

root = sys.argv[1]
title = re.sub(r'[^a-z0-9]+', '', sys.argv[2].lower()) if len(sys.argv) > 2 else ''
bad_parts = (
    'unins', 'setup', 'install', 'redist', 'dxsetup', 'dxwebsetup',
    'crashpad', 'crashhandler', 'crashreport', 'crashsender', 'oalinst',
    'ue4prereq', 'prereq', 'vcredist', 'dotnetfx', 'quicksfv',
)
suspicious = ('launcher', 'server', 'config', 'helper', 'updater', 'reporter')
prune = {'windows', 'users', 'programdata', 'openal', 'directx', 'redist',
         'redistributables', 'vrclient', 'openxr', 'proton_shortcuts',
         'internet explorer', 'common files', 'wine', 'mono', 'gecko'}
best = None

def norm(value):
    return re.sub(r'[^a-z0-9]+', '', value.lower())

def common_prefix(left, right):
    count = 0
    for a, b in zip(left, right):
        if a != b:
            break
        count += 1
    return count

for dirpath, dirs, files in os.walk(root):
    depth = dirpath[len(root):].count(os.sep)
    if depth > 5:
        dirs[:] = []
        continue
    dirs[:] = [d for d in dirs if d.lower() not in prune]
    for name in files:
        lower = name.lower()
        if not lower.endswith('.exe'):
            continue
        if any(part in lower for part in bad_parts):
            continue
        path = os.path.join(dirpath, name)
        try:
            size = os.path.getsize(path)
        except OSError:
            continue
        if size <= 0:
            continue
        stem = norm(os.path.splitext(name)[0])
        score = min(size // (8 * 1024 * 1024), 30)
        if title:
            if stem == title:
                score += 100
            elif stem.startswith(title) or title.startswith(stem):
                score += 60
            elif common_prefix(stem, title) >= 4:
                score += 20
        path_lower = path.lower()
        if '/binaries/win64/' in path_lower or '\\binaries\\win64\\' in path_lower:
            score += 60
        if lower.endswith('win64-shipping.exe'):
            score += 80
        if any(part in lower for part in suspicious):
            score -= 80
        score -= depth * 5
        if best is None or score > best[0]:
            best = (score, path)

if best:
    print(best[1])
PY
        return
    fi
    find "$root" -maxdepth 5 -type f -iname '*.exe' -printf '%s %p\n' 2>/dev/null |
        while IFS= read -r line; do
            size=${line%% *}
            file=${line#* }
            if [ "$size" -gt 0 ] 2>/dev/null && ! is_installer_exe "$file"; then
                printf '%s %s\n' "$size" "$file"
            fi
        done |
        sort -nr |
        head -1 |
        cut -d' ' -f2-
}

snapshot_install_dirs() {
    SNAPSHOT="$CACHE_ROOT/install_snapshot_$GAME_ID"
    rm -rf "$SNAPSHOT"
    mkdir -p "$SNAPSHOT"
    scan_install_dirs > "$SNAPSHOT/before.txt"
}

scan_install_dirs() {
    drive="$WINE_PREFIX/drive_c"
    [ -d "$drive" ] || return 0
    find "$drive" -mindepth 1 -maxdepth 4 \
        \( -path "$drive/windows" -o -path "$drive/users" -o -path "$drive/ProgramData" \) -prune \
        -o -type d -print 2>/dev/null | sort -u
}

add_install_candidate() {
    path="$1"
    depth="${2:-0}"
    [ -d "$path" ] || return 0
    [ "$depth" -le 5 ] || return 0
    is_system_path "$path" && return 0
    name=$(basename "$path")
    lower=$(printf '%s' "$name" | tr '[:upper:]' '[:lower:]')
    is_system_folder "$lower" && return 0

    # A real game folder usually has a direct .exe. Containers such as
    # `Games`, `GOG Games` or a launcher folder do not, so recurse into their
    # children instead of moving the whole container into the library.
    direct=0
    for file in "$path"/*; do
        [ -f "$file" ] || continue
        case "$(printf '%s' "$file" | tr '[:upper:]' '[:lower:]')" in
            *.exe)
                if ! is_installer_exe "$file"; then
                    direct=1
                    break
                fi
                ;;
        esac
    done
    if [ "$direct" = "1" ]; then
        exe=$(find_main_exe "$path" "$TITLE")
        [ -n "$exe" ] || return 0
        printf '%s\n' "$path" >> "$SNAPSHOT/candidates.txt"
        return 0
    fi
    for child in "$path"/*; do
        [ -d "$child" ] || continue
        add_install_candidate "$child" $((depth + 1))
    done
}

safe_game_name() {
    name=$(printf '%s' "$TITLE" | tr '/\\:*?"<>|' '________' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
    [ -n "$name" ] || name="OrbitaGame"
    printf '%s\n' "$name"
}

move_installed_games() {
    MOVE_FAILED=0
    MOVED=0
    [ -d "$GAMES_DIR" ] || mkdir -p "$GAMES_DIR"
    scan_install_dirs > "$SNAPSHOT/after.txt"
    comm -13 "$SNAPSHOT/before.txt" "$SNAPSHOT/after.txt" > "$SNAPSHOT/new.txt"
    if [ -d "$WINE_PREFIX/drive_c/OrbitaTarget" ]; then
        printf '%s\n' "$WINE_PREFIX/drive_c/OrbitaTarget" >> "$SNAPSHOT/new.txt"
    fi
    sort -u "$SNAPSHOT/new.txt" > "$SNAPSHOT/new-sorted.txt"
    : > "$SNAPSHOT/candidates.txt"
    while IFS= read -r path; do
        add_install_candidate "$path"
    done < "$SNAPSHOT/new-sorted.txt"
    if [ ! -s "$SNAPSHOT/candidates.txt" ]; then
        return 0
    fi
    awk '{ print length($0), $0 }' "$SNAPSHOT/candidates.txt" |
        sort -n |
        cut -d' ' -f2- > "$SNAPSHOT/candidates-sorted.txt"
    while IFS= read -r path; do
        [ -d "$path" ] || continue
        exe=$(find_main_exe "$path" "$TITLE")
        [ -n "$exe" ] || continue
        name=$(basename "$path")
        if [ "$name" = "OrbitaTarget" ]; then
            name=$(safe_game_name)
        fi
        target="$GAMES_DIR/$name"
        suffix=2
        while [ -e "$target" ]; do
            target="$GAMES_DIR/$name-$suffix"
            suffix=$((suffix + 1))
        done
        if mv "$path" "$target" 2>/dev/null; then
            MOVED=$((MOVED + 1))
            touch "$target/.orbita-source-complete" 2>/dev/null || true
            echo "Orbita: moved installed game $path -> $target" >&2
        else
            echo "Orbita: cannot move installed game $path" >&2
            MOVE_FAILED=1
        fi
    done < "$SNAPSHOT/candidates-sorted.txt"
}

collect_z_installs() {
    RESULT_DIR="$CACHE_ROOT/install-results"
    RESULT_FILE="$RESULT_DIR/$GAME_ID.txt"
    mkdir -p "$RESULT_DIR"
    : > "$RESULT_FILE"
    for reg in "$WINE_PREFIX/system.reg" "$WINE_PREFIX/user.reg"; do
        [ -f "$reg" ] || continue
        grep -o '"InstallLocation"="[^"]*"' "$reg" 2>/dev/null |
            sed 's/^"InstallLocation"="//; s/"$//' |
            while IFS= read -r location; do
                case "$location" in
                    Z:*|z:*) ;;
                    *) continue ;;
                esac
                path=$(printf '%s' "$location" | sed 's/^[Zz]://' | sed 's#\\\\#/#g' | tr -s '/')
                [ -n "$path" ] || continue
                path="/$path"
                [ -d "$path" ] || continue
                case "$path" in
                    "$WINE_PREFIX"/*) continue ;;
                esac
                exe=$(find_main_exe "$path" "$TITLE")
                [ -n "$exe" ] || continue
                printf '%s\n' "$exe" >> "$RESULT_FILE"
            done
    done
    if [ -s "$RESULT_FILE" ]; then
        echo "Orbita: saved installed game paths to $RESULT_FILE" >&2
    else
        rm -f "$RESULT_FILE"
    fi
}

RUN_GAME="$GAME"
STAGE=""
RUN_ARGS="${ORBITA_GAME_ARGS:-}"
if [ "$INSTALLER" = "1" ] && [ -z "$RUN_ARGS" ]; then
    RUN_ARGS='/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=C:\OrbitaTarget'
fi
if [ "$INSTALLER" = "1" ]; then
    # FitGirl/Igruha/Inno installers often use ANSI paths and cannot find
    # data.bin if the repack lives in a Cyrillic directory. Stage symlinks in
    # an ASCII cache path and launch setup.exe from there.
    STAGE="$CACHE_ROOT/installer_stage_$GAME_ID"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    if [ -d "$GAME_DIR" ]; then
        for entry in "$GAME_DIR"/*; do
            [ -e "$entry" ] || continue
            ln -s "$entry" "$STAGE/$(basename "$entry")" 2>/dev/null ||                 cp -a "$entry" "$STAGE/" 2>/dev/null || true
        done
        REL=$(realpath --relative-to="$GAME_DIR" "$GAME" 2>/dev/null || basename "$GAME")
        RUN_GAME="$STAGE/$REL"
        cd "$STAGE" || true
    else
        cd "$GAME_DIR" 2>/dev/null || true
    fi
    snapshot_install_dirs
fi

if [ -x "$UMU" ]; then
    if [ -n "$RUN_ARGS" ]; then
        # Deliberate word splitting: callers pass a simple space-separated
        # argument list (e.g. silent installer flags).
        # shellcheck disable=SC2086
        "$UMU" "$RUN_GAME" $RUN_ARGS
    else
        "$UMU" "$RUN_GAME"
    fi
    STATUS=$?
else
    if [ -n "$RUN_ARGS" ]; then
        # shellcheck disable=SC2086
        "$PROTON/proton" run "$RUN_GAME" $RUN_ARGS
    else
        "$PROTON/proton" run "$RUN_GAME"
    fi
    STATUS=$?
fi

# umu/proton may return after spawning the installer wrapper. Wait for the
# prefix's wineserver so XTool/setup child processes finish.
if [ -x "$PROTON/files/bin/wineserver" ]; then
    WINEPREFIX="$WINE_PREFIX" "$PROTON/files/bin/wineserver" -w 2>/dev/null || true
fi

if [ "$INSTALLER" = "1" ]; then
    # Force-stop any stragglers, move games out of the throwaway prefix, and
    # only then remove it.
    if [ -x "$PROTON/files/bin/wineserver" ]; then
        WINEPREFIX="$WINE_PREFIX" "$PROTON/files/bin/wineserver" -k 2>/dev/null || true
    fi
    collect_z_installs
    move_installed_games
    if [ "${MOVE_FAILED:-0}" = "0" ] && { [ "${MOVED:-0}" -gt 0 ] || [ -s "${RESULT_FILE:-}" ]; }; then
        touch "$GAME_DIR/.orbita-installed" 2>/dev/null || true
        rm -rf "$TEMP_ROOT" "$SNAPSHOT"
    else
        echo "Orbita: keeping temporary prefix; no installed game was moved: $TEMP_ROOT" >&2
    fi
    if [ -n "$STAGE" ]; then
        rm -rf "$STAGE"
    fi
fi

exit "$STATUS"
