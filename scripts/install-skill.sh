#!/usr/bin/env bash
# Install the codec agent skill for OpenCode, Kilo Code, and Claude Code.
# Safe to run repeatedly; an existing skill directory or link is backed up.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: scripts/install-skill.sh [--dry-run] [--opencode] [--kilo] [--claude]

Links skills/codec from this repository into each agent's global skills
directory. Default: all three agents.

  OpenCode   ${XDG_CONFIG_HOME:-$HOME/.config}/opencode/skills/codec
  Kilo Code  $HOME/.kilocode/skills/codec
  Claude     ${CLAUDE_CONFIG_DIR:-$HOME/.claude}/skills/codec
USAGE
}

install_opencode=true
install_kilo=true
install_claude=true
dry_run=false
for argument in "$@"; do
  case "$argument" in
    --opencode) install_kilo=false; install_claude=false ;;
    --kilo) install_opencode=false; install_claude=false ;;
    --claude) install_opencode=false; install_kilo=false ;;
    --dry-run) dry_run=true ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'Unknown argument: %s\n' "$argument" >&2; usage >&2; exit 2 ;;
  esac
done

repository_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
skill_dir="$repository_dir/skills/codec"
xdg_config_dir="${XDG_CONFIG_HOME:-$HOME/.config}"
claude_dir="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"

[[ -f "$skill_dir/SKILL.md" ]] || {
  printf 'Missing skill: %s\n' "$skill_dir/SKILL.md" >&2
  exit 1
}

link_skill() {
  local target="$1"
  if [[ -L "$target" ]] && [[ "$(readlink "$target")" == "$skill_dir" ]]; then
    printf 'Already installed: %s\n' "$target"
    return
  fi
  if "$dry_run"; then
    printf 'Would link: %s -> %s\n' "$target" "$skill_dir"
    if [[ -e "$target" || -L "$target" ]]; then
      printf 'Would back up existing skill: %s\n' "$target"
    fi
    return
  fi
  mkdir -p -- "$(dirname -- "$target")"
  if [[ -e "$target" || -L "$target" ]]; then
    local backup="$target.backup-$(date +%Y%m%d-%H%M%S)-$$"
    mv -- "$target" "$backup"
    printf 'Backup: %s\n' "$backup"
  fi
  ln -s -- "$skill_dir" "$target"
  printf 'Installed: %s -> %s\n' "$target" "$skill_dir"
}

if "$install_opencode"; then
  link_skill "$xdg_config_dir/opencode/skills/codec"
fi
if "$install_kilo"; then
  link_skill "$HOME/.kilocode/skills/codec"
fi
if "$install_claude"; then
  link_skill "$claude_dir/skills/codec"
fi
