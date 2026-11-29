#!/bin/sh
# 7c-launch.sh <head8> <before8>: fetch the 7c files, make the pace worktrees, start the runs.
set -eu
H=$1
HB=$2
RUNS=/home/sjors/personal/dev/slopvac/.git/runs
WT=/home/sjors/personal/dev/slopvac-wt
cd /home/sjors/personal/dev/slopvac
git fetch -q origin
for f in 7c-chain-$H.steps 7c-disc-before-$HB.steps 7c-disc-after-$H.steps 7c-brk-$H.steps 7c-b1.patch 7c-b2.patch 7c-b3.patch 7c-b4.patch 7c-b5.patch 7c-b6.patch 7c-b7.patch; do
  git show origin/8l4.21/7c-steps:$f > $RUNS/$f
done
for w in 7c-fixb-$HB:$HB 7c-chain-$H:$H 7c-brk-$H:$H; do
  git worktree add --detach $WT/${w%%:*} ${w##*:}
  for r in /home/sjors /local/home/sjors; do
    echo $r/personal/dev/slopvac-wt/${w%%:*} >> /home/sjors/remove-me.txt
    echo $r/personal/dev/slopvac-wt/${w%%:*} >> $RUNS/remove-me.txt
  done
done
S="/home/sjors/.local/bin/slopvac-steps $RUNS"
~/.local/bin/slopvac-heavy 7c-chain-$H $WT/7c-chain-$H "$S/7c-chain-$H.steps" > /dev/null 2>&1 < /dev/null &
~/.local/bin/slopvac-heavy 7c-discb-$HB $WT/7c-fixb-$HB "$S/7c-disc-before-$HB.steps" > /dev/null 2>&1 < /dev/null &
~/.local/bin/slopvac-heavy 7c-brk-$H $WT/7c-brk-$H "$S/7c-brk-$H.steps" > /dev/null 2>&1 < /dev/null &
sleep 2
ls $RUNS | grep $H
