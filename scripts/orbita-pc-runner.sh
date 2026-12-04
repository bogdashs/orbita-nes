#!/bin/sh
# Orbita PC launcher: GE-Proton + umu-launcher.
# Usage: orbita-pc.sh <game.exe> <game-dir> <title>
# ORBITA_INSTALLER=1 enables the safe installer profile.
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

DATA_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/orbita/proton"
SLUG=$(printf '%s' "$GAME_DIR" | sha1sum | cut -c1-16)
PROTON_ID=$(printf '%s' "$(basename "$PROTON")" | tr ' /' '__' | tr -cd 'A-Za-z0-9._-')
COMPAT="${ORBITA_PROTON_PREFIX:-}"
if [ -z "$COMPAT" ]; then
    case "$GAME_DIR" in
        */pfx/drive_c/*)
            COMPAT="${GAME_DIR%%/pfx/drive_c/*}"
            ;;
        *)
            COMPAT="$DATA_ROOT/$SLUG/$PROTON_ID"
            ;;
    esac
fi

# Auto-imported Proton prefixes point at the compat-data directory (which
# contains pfx). A few older entries point directly at a Wine prefix.
if [ -d "$COMPAT/drive_c" ] && [ ! -d "$COMPAT/pfx" ]; then
    COMPAT_ROOT="$COMPAT"
    WINE_PREFIX="$COMPAT"
else
    COMPAT_ROOT="$COMPAT"
    WINE_PREFIX="$COMPAT/pfx"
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
    # GDI-compatible compatibility profile in the *same* prefix.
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

if [ -x "$UMU" ]; then
    "$UMU" "$GAME"
    STATUS=$?
else
    "$PROTON/proton" run "$GAME"
    STATUS=$?
fi

# umu/proton may return after spawning the installer wrapper. Wait for the
# prefix's wineserver so XTool/setup child processes finish before Orbita
# rescans the prefix and enables "Play".
if [ -x "$PROTON/files/bin/wineserver" ]; then
    WINEPREFIX="$WINE_PREFIX" "$PROTON/files/bin/wineserver" -w 2>/dev/null || true
fi
exit "$STATUS"
