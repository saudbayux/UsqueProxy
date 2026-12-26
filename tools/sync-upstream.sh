#!/usr/bin/env bash
# 文件: tools/sync-upstream.sh
# 功能: 把上游 NetProxy 与 usque-app 的最新 tag 重建到 `upstream` 分支，再合并进当前分支。
#       我们自己的改造只放在 main 分支上，upstream 分支永远保持两份上游源码的原样组合。
# 用法: bash tools/sync-upstream.sh [--no-merge]
# 依赖: git、tar
set -euo pipefail

NP_URL="${NP_URL:-https://github.com/NetProxy-Project/NetProxy.git}"
US_URL="${US_URL:-https://github.com/GeorgeXie2333/usque-app.git}"
NP_REMOTE="${NP_REMOTE:-upstream-np}"
US_REMOTE="${US_REMOTE:-upstream-usque}"
UPSTREAM_BRANCH="${UPSTREAM_BRANCH:-upstream}"
NO_MERGE=false
[ "${1:-}" != "--no-merge" ] || NO_MERGE=true

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ensure_remote() {
  local name="$1" url="$2"
  if git remote get-url "$name" >/dev/null 2>&1; then
    git remote set-url "$name" "$url"
  else
    git remote add "$name" "$url"
  fi
}

latest_tag() {
  local url="$1"
  git ls-remote --tags --refs "$url" 'v*' 2>/dev/null \
    | awk '{print $2}' | sed 's#refs/tags/##' \
    | grep -E '^v[0-9]+(\.[0-9]+)+$' | sort -V | tail -n 1
}

ensure_remote "$NP_REMOTE" "$NP_URL"
ensure_remote "$US_REMOTE" "$US_URL"

NP_TAG="${NP_TAG:-$(latest_tag "$NP_URL")}"
US_TAG="${US_TAG:-$(latest_tag "$US_URL")}"
if [ -z "$NP_TAG" ] || [ -z "$US_TAG" ]; then
  echo "无法解析上游 tag（网络不可用或仓库地址变化）" >&2
  exit 1
fi

json_get() {
  [ -f .upstream.json ] || return 0
  sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p" .upstream.json | head -n 1
}
CURRENT_NP="$(json_get netproxy)"
CURRENT_US="$(json_get usque)"
if [ "$NP_TAG" = "$CURRENT_NP" ] && [ "$US_TAG" = "$CURRENT_US" ] && [ "${FORCE_SYNC:-0}" != 1 ]; then
  echo "已是最新：NetProxy $NP_TAG / usque-app $US_TAG"
  exit 0
fi

echo "同步上游：NetProxy ${CURRENT_NP:-?} → $NP_TAG，usque-app ${CURRENT_US:-?} → $US_TAG"

git fetch --no-tags "$NP_REMOTE" "refs/tags/$NP_TAG:refs/tags/$NP_TAG" --force
git fetch --no-tags "$US_REMOTE" "refs/tags/$US_TAG:refs/tags/$US_TAG" --force

tmp="$(mktemp -d)"
wt="$(mktemp -d)"
cleanup() {
  git worktree remove --force "$wt" >/dev/null 2>&1 || rm -rf "$wt"
  rm -rf "$tmp"
}
trap cleanup EXIT

git archive "$NP_TAG" | tar -x -C "$tmp"
# usque-app 源码放在 usque/ 子目录
rm -rf "$tmp/usque"
mkdir -p "$tmp/usque"
git archive "$US_TAG" | tar -x -C "$tmp/usque"
rm -rf "$tmp/usque/.github"

# 上游的 GitHub Actions 由本仓库自己的 .github/workflows/usqueproxy.yml 取代
rm -rf "$tmp/.github/workflows"
mkdir -p "$tmp/.github/workflows"
cp .github/workflows/*.yml "$tmp/.github/workflows/"

# 让 upstream 分支也带上 UsqueProxy.apk 忽略项（与 main 的 .gitignore 一致），避免合并时冲突
if ! grep -qx 'src/packaging/android/UsqueProxy.apk' "$tmp/.gitignore"; then
  sed -i 's#^src/packaging/android/NetProxy.apk$#src/packaging/android/NetProxy.apk\nsrc/packaging/android/UsqueProxy.apk#' "$tmp/.gitignore"
fi

printf '{\n  "netproxy": "%s",\n  "usque": "%s"\n}\n' "$NP_TAG" "$US_TAG" > "$tmp/.upstream.json"

if git show-ref --verify --quiet "refs/heads/$UPSTREAM_BRANCH"; then
  git worktree add --force "$wt" "$UPSTREAM_BRANCH" >/dev/null
else
  git worktree add --detach "$wt" >/dev/null
  git -C "$wt" checkout --orphan "$UPSTREAM_BRANCH" >/dev/null 2>&1
fi

find "$wt" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -a "$tmp/." "$wt/"
git -C "$wt" add -A
if git -C "$wt" diff --cached --quiet; then
  echo "upstream 分支树未变化"
else
  git -C "$wt" commit -q -m "chore: 同步上游 NetProxy $NP_TAG 与 usque-app $US_TAG 源码"
  echo "已更新 $UPSTREAM_BRANCH 分支：$(git -C "$wt" rev-parse --short HEAD)"
fi
cleanup
trap - EXIT

if [ "$NO_MERGE" = true ]; then
  exit 0
fi

branch="$(git rev-parse --abbrev-ref HEAD)"
if [ "$branch" = "$UPSTREAM_BRANCH" ]; then
  echo "当前就在 $UPSTREAM_BRANCH 分支，跳过合并"
  exit 0
fi
if git merge-base --is-ancestor "$UPSTREAM_BRANCH" HEAD; then
  echo "$branch 已包含最新的 $UPSTREAM_BRANCH"
  exit 0
fi
if git merge --no-edit -m "merge: 同步上游 NetProxy $NP_TAG / usque-app $US_TAG" "$UPSTREAM_BRANCH"; then
  echo "已合并 $UPSTREAM_BRANCH 到 $branch"
else
  echo "合并存在冲突：请手动解决后 git add -A && git commit（通常集中在 customize.sh / module.prop / AndroidManifest.xml 的改动处）" >&2
  exit 3
fi
