#!/usr/bin/env bash
set -euo pipefail

AXONING_RAW="https://raw.githubusercontent.com/Melati-Network/axoning/main"
AXONING_GIT="https://github.com/Melati-Network/axoning.git"
AXON_GIT="https://github.com/Melati-Network/axon-lang.git"

WITH_CLI=0
for arg in "$@"; do
    case "$arg" in
        --with-cli|--with-compiler) WITH_CLI=1 ;;
        -h|--help)
            cat <<'EOF'
Usage: install-skill.sh [--with-cli]

Installs the official AXONING skill pack into:
  - ~/.gemini/config/skills/axoning  (Antigravity / AGY)
  - ~/.claude/skills/axoning         (Claude Code)
  - ~/.codex/skills/axoning          (OpenAI Codex)
  - ~/.agents/skills/axoning         (Open Agent Skills standard)

Options:
  --with-cli   Also install `axonc` and `axoning` globally via `cargo install`.
EOF
            exit 0
            ;;
        *)
            echo "error: unknown option '$arg'" >&2
            exit 1
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || pwd)"
LOCAL_SKILL_DIR=""
if [[ -f "$SCRIPT_DIR/../.agents/skills/axoning/SKILL.md" ]]; then
    LOCAL_SKILL_DIR="$(cd "$SCRIPT_DIR/../.agents/skills/axoning" && pwd)"
elif [[ -f "./.agents/skills/axoning/SKILL.md" ]]; then
    LOCAL_SKILL_DIR="$(cd "./.agents/skills/axoning" && pwd)"
fi

TMP_DIR=""
cleanup() {
    if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
        rm -rf "$TMP_DIR"
    fi
}
trap cleanup EXIT

if [[ -n "$LOCAL_SKILL_DIR" ]]; then
    SRC_DIR="$LOCAL_SKILL_DIR"
else
    TMP_DIR="$(mktemp -d)"
    SRC_DIR="$TMP_DIR/axoning"
    mkdir -p "$SRC_DIR/references"
    curl -fsSL "$AXONING_RAW/.agents/skills/axoning/SKILL.md" -o "$SRC_DIR/SKILL.md"
    curl -fsSL "$AXONING_RAW/.agents/skills/axoning/references/workflow.md" -o "$SRC_DIR/references/workflow.md"
fi

TARGETS=(
    "$HOME/.gemini/config/skills/axoning"
    "$HOME/.claude/skills/axoning"
    "$HOME/.codex/skills/axoning"
    "$HOME/.agents/skills/axoning"
)

echo "Installing AXONING v2.1 skill pack..."
for dest in "${TARGETS[@]}"; do
    mkdir -p "$dest/references"
    cp "$SRC_DIR/SKILL.md" "$dest/SKILL.md"
    cp "$SRC_DIR/references/workflow.md" "$dest/references/workflow.md"
    echo "  -> $dest"
done

if [[ "$WITH_CLI" -eq 1 ]]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "warning: cargo not found; install Rust first to build axonc & axoning." >&2
    else
        command -v axonc >/dev/null 2>&1 || cargo install --git "$AXON_GIT"
        if [[ -f "./Cargo.toml" ]] && grep -q 'name = "axoning"' ./Cargo.toml; then
            cargo install --path .
        else
            cargo install --git "$AXONING_GIT"
        fi
    fi
fi

echo ""
echo "Done! AXONING skill pack installed for AGY, Claude Code, and Codex."
command -v axoning >/dev/null 2>&1 && echo "  axoning: $(axoning version)" || echo "  Install CLI: cargo install --git $AXONING_GIT"
command -v axonc >/dev/null 2>&1 && echo "  axonc:   $(axonc version)" || echo "  Install compiler: cargo install --git $AXON_GIT"
