#!/bin/bash
# Builds the fictional terminal scenes for HYPRSHELL press images in /tmp/hyprshell-demo.
set -e
D=/tmp/hyprshell-demo
rm -rf "$D"; mkdir -p "$D/nebula-renderer" "$D/spore-sim" "$D/atlas-api" "$D/orbit-site"
cat > "$D/render.sh" <<'R'
#!/bin/bash
g=$'\e[32m'; d=$'\e[2m'; b=$'\e[1m'; c=$'\e[36m'; m=$'\e[35m'; y=$'\e[33m'; r=$'\e[0m'
echo "${b}nebula-renderer${r} ${d}render${r} shot_04 ${d}--res${r} 3840x2160 ${d}--frames${r} 2400"
echo
printf "  ${c}%-34s${r} ${g}done${r}  ${d}%s${r}\n" "compile shaders (148)" "0.8 s"
printf "  ${c}%-34s${r} ${g}done${r}  ${d}%s${r}\n" "build BVH, 2.1M triangles" "1.4 s"
printf "  ${c}%-34s${r} ${g}done${r}  ${d}%s${r}\n" "pass 1/3  depth + normals" "3 min 12 s"
printf "  ${c}%-34s${r} ${g}done${r}  ${d}%s${r}\n" "pass 2/3  volumetrics" "9 min 40 s"
printf "  ${m}%-34s${r} ${y}%s${r}${d}%s${r} %s\n" "pass 3/3  bloom + grade" "████████████████████" "░░░░" " 83%  frame 1992/2400"
echo
echo "  ${d}gpu${r} 97%   ${d}vram${r} 14.6 GB   ${d}eta${r} 2 min 05 s"
echo
R
cat > "$D/agent.sh" <<'R'
#!/bin/bash
d=$'\e[2m'; b=$'\e[1m'; g=$'\e[32m'; y=$'\e[33m'; c=$'\e[36m'; r=$'\e[0m'
echo "${d}>${r} Add rate limiting to the public endpoints"
echo
echo "${c}*${r} Read ${b}src/router.ts${r} and ${b}src/keys.ts${r}"
echo "${c}*${r} Wrote ${b}src/limits.ts${r}  ${g}+84${r}"
echo "${c}*${r} Ran the tests  ${g}212 passed${r}"
echo
echo "Done. Limits are per key, 600 a minute, with a 429 and Retry-After."
echo
echo "${y}Want me to add the dashboard?${r}"
echo
R
cd "$D/spore-sim"
git init -q -b main
git config user.name "Alex"; git config user.email "alex@example.com"
n=0; c() { n=$((n+1)); echo "$1" > "step_$n.txt"; git add -A; GIT_AUTHOR_DATE="$2" GIT_COMMITTER_DATE="$2" git commit -qm "$1"; }
c "Seed spores from a noise field" "2026-11-20T10:00:00"
c "Gray-Scott solver on the GPU" "2026-11-21T11:00:00"
c "Add mold color pass" "2026-11-22T12:00:00"
git checkout -qb coral-look
c "Tune kill rate for a coral look" "2026-11-23T09:00:00"
c "Slow the feed rate near the edges" "2026-11-24T15:00:00"
git checkout -q main
c "Export frames as EXR" "2026-11-25T10:30:00"
GIT_AUTHOR_DATE="2026-11-26T12:00:00" GIT_COMMITTER_DATE="2026-11-26T12:00:00" git merge -q --no-ff coral-look -m "Merge coral-look"
c "Fix clumping at frame 0" "2026-11-27T16:00:00"
c "Grade pass: deeper blacks" "2026-11-28T18:00:00"
git tag v0.4.0
c "Batch renders for the spring show" "2026-11-29T20:00:00"
echo "draft" > growth.wgsl
echo "ok"
