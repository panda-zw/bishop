# ---------------------------------------------------------------------------
# Paths + project config defaults. SCRIPT_DIR honours the DEPLOY_PROJECT_ROOT
# override so Bishop can spawn this script against a project directory that
# differs from where the script itself lives.
# ---------------------------------------------------------------------------

SCRIPT_DIR="${DEPLOY_PROJECT_ROOT:-$(cd "$(dirname "$0")" && pwd)}"
DEPLOY_DIR="${SCRIPT_DIR}/.deploy/infra"
REMOTES_DIR="${SCRIPT_DIR}/.deploy/remotes"
CACHE_DIR="${SCRIPT_DIR}/.deploy/cache"
CONFIG_FILE="${SCRIPT_DIR}/.deploy/config"

# ---------------------------------------------------------------------------
# Load project config (with defaults)
# ---------------------------------------------------------------------------

HEALTH_PATH="/health"
APP_PORT=3000
HEALTH_MATCH="ok"
EXTRA_CONTAINERS=""
DATA_DIRS=""
AUTO_SECRETS=""
DOMAIN_TEMPLATES=""

# Quote a value for writing into .deploy/config (sourced as bash): single
# quotes keep `${DOMAIN}`, `$` and backticks literal.
sh_quote() {
  local s=${1//\'/\'\\\'\'}
  printf "'%s'" "$s"
}

# Format a value for an app .env file, which docker compose reads as data
# (never as shell). Plain values are written as they are. Compose would
# expand `$VAR` and drop a ` #comment` in unquoted values, so values with
# `$` or `#`, or with spaces at either end, are single-quoted, which compose
# keeps literal (a value that itself contains `'` is left as is).
dotenv_value() {
  local v="$1"
  case "$v" in
    *\'*) ;;
    *'$'*|*'#'*|' '*|*' ') v="'${v}'" ;;
  esac
  printf '%s' "$v"
}

load_config() {
  [ -f "$CONFIG_FILE" ] || return 0
  # Older configs wrote DOMAIN_TEMPLATES in double quotes, so `${DOMAIN}`
  # expands while sourcing (and aborts under `set -u`). Define it as its own
  # literal placeholder for the duration of the source.
  local DOMAIN='${DOMAIN}'
  set -a; source "$CONFIG_FILE"; set +a
}

load_config
