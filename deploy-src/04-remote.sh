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
# GitHub repo + DNS helpers
# ---------------------------------------------------------------------------

# owner/repo of the project's GitHub `origin`, lowercased: GHCR only accepts
# lowercase image names, so ghcr.io/Org/Repo is rejected. Prints nothing
# when there is no origin. Returns 2 (printing nothing) when origin isn't a
# github.com repository.
github_repo() {
  local url repo
  url=$(git -C "$SCRIPT_DIR" remote get-url origin 2>/dev/null) || return 0
  [ -n "$url" ] || return 0
  case "$url" in
    https://github.com/*|http://github.com/*) repo="${url#*://github.com/}" ;;
    https://*@github.com/*) repo="${url#*@github.com/}" ;;
    git@github.com:*) repo="${url#git@github.com:}" ;;
    ssh://git@github.com/*) repo="${url#ssh://git@github.com/}" ;;
    *) return 2 ;;
  esac
  repo="${repo%/}"
  repo="${repo%.git}"
  case "$repo" in
    */*/*|/*|*/|"") return 2 ;;
    *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._/-]*) return 2 ;;
    */*) ;;
    *) return 2 ;;
  esac
  printf '%s' "$repo" | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz'
}

# The origin URL for messages, without credentials embedded in it.
github_origin_url() {
  git -C "$SCRIPT_DIR" remote get-url origin 2>/dev/null | sed -E 's#//[^/@]*@#//#' || true
}

# Error for an origin that isn't on github.com.
not_github_error() {
  error "The git remote 'origin' ($(github_origin_url)) isn't a github.com repository. Images are pushed to GitHub Container Registry as ghcr.io/<owner>/<repo>, so origin must point at GitHub."
}

# Is $1 a dotted IPv4 address?
is_ipv4() {
  case "$1" in
    ""|*[!0123456789.]*|.*|*.|*..*) return 1 ;;
  esac
  local dots="${1//[!.]/}"
  [ "${#dots}" -eq 3 ]
}

# First IPv4 address $1 resolves to (CNAMEs skipped), or nothing. Returns 2
# when dig isn't installed. `|| true`: no answer is not an error under
# pipefail.
resolve_ipv4() {
  command -v dig >/dev/null 2>&1 || return 2
  local ip
  for ip in $(dig +short "$1" 2>/dev/null || true); do
    if is_ipv4 "$ip"; then
      printf '%s' "$ip"
      return 0
    fi
  done
  return 0
}

# IPv4 address of the SSH host: itself when it's already an address.
ssh_host_ipv4() {
  if is_ipv4 "$SSH_HOST"; then
    printf '%s' "$SSH_HOST"
  else
    resolve_ipv4 "$SSH_HOST" || true
  fi
}

# ---------------------------------------------------------------------------
# SSH helpers
# ---------------------------------------------------------------------------

# Options for every non-interactive ssh/scp:
# - BatchMode: fail instead of waiting for a password or passphrase nobody
#   can type (Bishop runs this with no terminal).
# - accept-new: trust a server's key the first time, but still refuse a key
#   that changed.
# - LogLevel=ERROR instead of -q: hides banners and "Permanently added"
#   notices but keeps real errors such as "Permission denied (publickey)".
SSH_OPTS=(-o BatchMode=yes -o StrictHostKeyChecking=accept-new -o LogLevel=ERROR)

remote() {
  ssh "${SSH_OPTS[@]}" -o ConnectTimeout=10 "${SSH_USER}@${SSH_HOST}" "$@"
}

# scp with the same options (-q only hides the progress meter).
rscp() {
  scp -q "${SSH_OPTS[@]}" "$@"
}

# Can we log in? Prints ssh's own error when not, then stops.
ssh_ok() {
  local err
  if err=$(ssh "${SSH_OPTS[@]}" -o ConnectTimeout=5 "${SSH_USER}@${SSH_HOST}" "echo ok" 2>&1 >/dev/null); then
    return 0
  fi
  SSH_ERROR="$err"
  return 1
}

SSH_ERROR=""
remote_check() {
  if ! ssh_ok; then
    [ -n "$SSH_ERROR" ] && printf '%s\n' "$SSH_ERROR" | sed 's/^/  ssh: /'
    error "Cannot SSH to ${SSH_USER}@${SSH_HOST}. Check your SSH key and server."
  fi
}
