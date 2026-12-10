# ---------------------------------------------------------------------------
# Input cache — remembers values between runs
# ---------------------------------------------------------------------------

# Path of the cache file for the current environment. Refuses environment
# names that could point outside .deploy/cache (e.g. ../x).
cache_file_path() {
  local env="${ENV_NAME:-_global}"
  if [ "$env" != "_global" ] && ! valid_env_name "$env"; then
    echo -e "${RED}[ERROR]${NC} Invalid environment name '${env}'" >&2
    return 1
  fi
  printf '%s' "${CACHE_DIR}/${env}"
}

cache_get() {
  local key="$1"
  local cache_file
  cache_file=$(cache_file_path) || return 0
  if [ -f "$cache_file" ]; then
    # `|| true`: a key that isn't cached yet is not an error (pipefail + set -e
    # would otherwise abort the caller).
    grep "^${key}=" "$cache_file" 2>/dev/null | head -1 | cut -d'=' -f2- || true
  fi
}

cache_set() {
  local key="$1"
  local value="$2"
  local cache_file
  cache_file=$(cache_file_path) || return 0
  mkdir -p "$CACHE_DIR"
  # Remove old entry, append new
  if [ -f "$cache_file" ]; then
    grep -v "^${key}=" "$cache_file" > "${cache_file}.tmp" 2>/dev/null || true
    mv "${cache_file}.tmp" "$cache_file"
  fi
  echo "${key}=${value}" >> "$cache_file"
}

# ---------------------------------------------------------------------------
# Interactive prompt helpers
# ---------------------------------------------------------------------------

# Bishop runs this script with stdin at /dev/null, and so does any CI job, so
# every prompt must cope with end of input: optional prompts fall back to
# their default, required ones stop with an error instead of looping forever,
# and confirm answers no.

# DEPLOY_ENV_<KEY>=value answers the prompt for KEY without asking.
env_override() {
  case "$1" in
    ""|[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_]*) return 0 ;;
    *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_]*) return 0 ;;
  esac
  local var="DEPLOY_ENV_$1"
  printf '%s' "${!var:-}"
}

# Stop because a required answer can't be read. Prints to stderr: prompts
# run inside $(...), where stdout is the answer.
# Usage: no_input [key] [what]
no_input() {
  local key="${1:-}" what="${2:-}"
  local msg="No input available"
  [ -n "$what" ] && msg="${msg} for \"${what}\""
  msg="${msg}. Run this in a terminal"
  [ -n "$key" ] && msg="${msg}, or pass the value as DEPLOY_ENV_${key}=<value>"
  echo -e "${RED}[ERROR]${NC} ${msg}." >&2
  exit 1
}

# Ask once. Prints the answer, or the default when the answer is empty.
# Returns 1 when there is no input at all (end of stdin).
# Usage: _prompt <text> [default]
_prompt() {
  local text="$1" default="${2:-}" result="" rc=0
  local label="${CYAN}[?]${NC} ${text}"
  [ -n "$default" ] && label="${label} [${default}]"
  read -rp "$(echo -e "${label}: ")" result || rc=$?
  if [ "$rc" -ne 0 ] && [ -z "$result" ]; then
    printf '%s\n' "$default"
    return 1
  fi
  printf '%s\n' "${result:-$default}"
}

prompt_default() {
  _prompt "$1" "${2:-}" || true
}

# Prompt with cache — checks cache for previous value, saves result
prompt_cached() {
  local key="$1"
  local prompt="$2"
  local fallback="${3:-}"
  local preset
  preset=$(env_override "$key")
  if [ -n "$preset" ]; then
    cache_set "$key" "$preset"
    printf '%s\n' "$preset"
    return 0
  fi
  local cached
  cached=$(cache_get "$key")
  local default="${cached:-$fallback}"
  local result
  result=$(prompt_default "$prompt" "$default")
  if [ -n "$result" ]; then
    cache_set "$key" "$result"
  fi
  printf '%s\n' "$result"
}

# Usage: prompt_required <text> [default] [key]
# key only names the DEPLOY_ENV_<key> variable in the error on end of input.
prompt_required() {
  local prompt="$1"
  local default="${2:-}"
  local key="${3:-}"
  local result=""
  while [ -z "$result" ]; do
    # At end of input the default (if any) is the answer.
    if ! result=$(_prompt "$prompt" "$default"); then
      [ -n "$result" ] || no_input "$key" "$prompt"
    fi
    if [ -z "$result" ]; then
      echo -e "${RED}  This field is required${NC}" >&2
    fi
  done
  printf '%s\n' "$result"
}

# Prompt required with cache
prompt_required_cached() {
  local key="$1"
  local prompt="$2"
  local fallback="${3:-}"
  local result
  result=$(env_override "$key")
  if [ -z "$result" ]; then
    local cached
    cached=$(cache_get "$key")
    result=$(prompt_required "$prompt" "${cached:-$fallback}" "$key") || exit 1
  fi
  cache_set "$key" "$result"
  printf '%s\n' "$result"
}

# y/n question. No input (end of stdin) counts as no.
confirm() {
  local result=""
  if ! read -rp "$(echo -e "${CYAN}[?]${NC} ${1} (y/n): ")" result && [ -z "$result" ]; then
    echo -e "${YELLOW}[WARN]${NC} No input for \"${1}\", answering no." >&2
    return 1
  fi
  [ "$result" = "y" ] || [ "$result" = "Y" ]
}

# Show numbered menu, sets MENU_RESULT to selected number (1-based)
# Usage: pick_option "Header" "option1" "option2" ...
MENU_RESULT=0
pick_option() {
  local header="$1"
  shift
  local options=("$@")

  echo ""
  echo -e "${BOLD}${header}${NC}"
  echo ""
  for i in "${!options[@]}"; do
    echo -e "  ${CYAN}$((i + 1))${NC}  ${options[$i]}"
  done
  echo ""

  local choice
  while true; do
    choice=""
    if ! read -rp "$(echo -e "${CYAN}[?]${NC} Select (1-${#options[@]}): ")" choice && [ -z "$choice" ]; then
      echo -e "${RED}[ERROR]${NC} No input available for \"${header}\". Run this in a terminal, or pass the command and environment as arguments: ./deploy <command> <environment> (see ./deploy --help)." >&2
      exit 1
    fi
    if [[ "$choice" =~ ^[0-9]+$ ]] && [ "$choice" -ge 1 ] && [ "$choice" -le "${#options[@]}" ]; then
      MENU_RESULT="$choice"
      return 0
    fi
    echo -e "${RED}  Invalid choice${NC}"
  done
}

# List remotes and let user pick one, or create new
# Sets ENV_NAME and calls parse_remote
pick_environment() {
  local remotes=()
  local remote_names=()

  if [ -d "$REMOTES_DIR" ] && [ "$(ls -A "$REMOTES_DIR" 2>/dev/null)" ]; then
    for f in "$REMOTES_DIR"/*; do
      [ -f "$f" ] || continue
      local name=$(basename "$f")
      local content=$(cat "$f" | tr -d '[:space:]')
      remote_names+=("$name")
      remotes+=("${name}  →  ${content}")
    done
  fi

  if [ ${#remotes[@]} -eq 0 ]; then
    warn "No environments configured yet."
    echo ""
    info "Let's set one up."
    COMMAND="init"
    cmd_init
    exit 0
  fi

  # Add "create new" option
  remotes+=("Create new environment")

  pick_option "Select environment" "${remotes[@]}"
  local selected=$?

  if [ "$selected" -gt "${#remote_names[@]}" ]; then
    # Selected "Create new"
    COMMAND="init"
    cmd_init
    exit 0
  fi

  ENV_NAME="${remote_names[$((selected - 1))]}"
  parse_remote
}
