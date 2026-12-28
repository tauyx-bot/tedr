$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..'
$commit = git -C $root rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0 -or !$commit) { throw '无法确认 Git 提交，已停止正式构建。' }
$changes = git -C $root status --porcelain=v1 --untracked-files=all --ignore-submodules=none
if ($LASTEXITCODE -ne 0) { throw '无法检查 Git 工作区，已停止正式构建。' }
if ($changes) { throw '存在未提交的修改或未跟踪文件，请先检查 git status 并提交代码，再进行正式构建。' }
$commit
