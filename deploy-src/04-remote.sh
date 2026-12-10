# =============================================================================
# Parse remote file into variables
# =============================================================================

# Environment names become file names (.deploy/remotes/<env>,
# .deploy/cache/<env>) and image tags, so keep them to lowercase letters,
# digits and hyphens. The case patterns spell the letters out: bracket ranges
# like [a-z] depend on the locale.
valid_env_name() {
  case "$1" in
    [abcdefghijklmnopqrstuvwxyz]*) ;;
    *) return 1 ;;
  esac
  case "$1" in
    *[!abcdefghijklmnopqrstuvwxyz0123456789-]*) return 1 ;;
  esac
  return 0
}

require_valid_env_name() {
  valid_env_name "$1" \
    || error "Invalid environment name '$1'. Use lowercase letters, digits and hyphens, starting with a letter (e.g. production, staging-2)."
}

# User, host, app name and domain go into ssh destinations and remote shell
# commands. Only plain names are allowed: a leading '-' would be read as an
# ssh option (e.g. -oProxyCommand=...), and quotes, spaces or '$' would run
# as shell on the server.
valid_remote_part() {
  case "$1" in
    ""|-*) return 1 ;;
    *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-]*) return 1 ;;
  esac
  return 0
}

# GitHub usernames: letters, digits and hyphens.
require_valid_github_user() {
  case "$1" in
    ""|-*|*[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-]*)
      error "Invalid GitHub username '$1'. It can only contain letters, digits and hyphens." ;;
  esac
}

# .env keys handled by `env get/set`: ^[A-Z_][A-Z0-9_]*$
require_valid_env_key() {
  case "$1" in
    ""|[!ABCDEFGHIJKLMNOPQRSTUVWXYZ_]*|*[!ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_]*)
      error "Invalid variable name '$1'. Use capital letters, digits and underscores, starting with a letter or underscore (e.g. API_URL)." ;;
  esac
}

# Usage: require_valid_remote_part <label> <value> <where>
require_valid_remote_part() {
  valid_remote_part "$2" \
    || error "Invalid ${1} '${2}' in ${3}. Only letters, digits, '.', '_' and '-' are allowed, and it can't start with '-'."
}

parse_remote() {
  require_valid_env_name "$ENV_NAME"
  REMOTE_FILE="${REMOTES_DIR}/${ENV_NAME}"

  if [ ! -f "$REMOTE_FILE" ]; then
    error "Remote '${ENV_NAME}' not found. Run: ./deploy init"
  fi

  REMOTE_RAW=$(tr -d '[:space:]' < "$REMOTE_FILE")

  case "$REMOTE_RAW" in
    *@*:*) ;;
    *) error "Remote '${ENV_NAME}' should look like user@host:app-name.domain (got '${REMOTE_RAW}'). Fix .deploy/remotes/${ENV_NAME}." ;;
  esac

  SSH_PART="${REMOTE_RAW%%:*}"
  APP_PART="${REMOTE_RAW#*:}"

  SSH_USER="${SSH_PART%%@*}"
  SSH_HOST="${SSH_PART#*@}"

  APP_NAME="${APP_PART%%.*}"
  APP_DOMAIN="${APP_PART#*.}"

  if [ "$APP_NAME" = "$APP_PART" ]; then
    APP_DOMAIN=""
  fi

  local where=".deploy/remotes/${ENV_NAME}"
  require_valid_remote_part "SSH user" "$SSH_USER" "$where"
  require_valid_remote_part "SSH host" "$SSH_HOST" "$where"
  require_valid_remote_part "app name" "$APP_NAME" "$where"
  if [ -n "$APP_DOMAIN" ]; then
    require_valid_remote_part "domain" "$APP_DOMAIN" "$where"
  fi

  APP_DIR="/opt/apps/${APP_NAME}"
  DATA_DIR="/mnt/data/apps/${APP_NAME}"
}

# ---------------------------------------------------------------------------
# SSH helpers
# ---------------------------------------------------------------------------

remote() {
  ssh -q -o ConnectTimeout=10 "${SSH_USER}@${SSH_HOST}" "$@"
}

remote_check() {
  ssh -q -o ConnectTimeout=5 "${SSH_USER}@${SSH_HOST}" "echo ok" > /dev/null 2>&1 \
    || error "Cannot SSH to ${SSH_USER}@${SSH_HOST}. Check your SSH key and server."
}
