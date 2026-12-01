#!/usr/bin/env bash
# §7‑97 / م‑٥ — بوابة `test-hooks`. ليست جوفاء: لكل تحقّق ضبط موجب وسالب.
# المخرج: 0 = البوابة مرّت، 1 = خرق.
set -uo pipefail

FAIL=0
say() { printf '%s\n' "$*"; }
ok()  { say "  ✅ $*"; }
bad() { say "  ❌ $*"; FAIL=1; }

say "== 1) بناء الإصدار بلا العلم (يجب أن ينجح) =="
if cargo build --release --quiet 2>/tmp/gate_build.err; then ok "cargo build --release"; else bad "cargo build --release فشل"; fi

say "== 2) البرهان على الغياب: سطح المكتبة بلا العلم =="
# ملاحظة مقيسة: برهان `nm` **جوفاء** هنا — الإصدار مضغوط (strip=true) وبـLTO،
# فـ`nm` يعطي 0 رمز حتى مع تشغيل العلم. البرهان الصحيح هو التصريف.
PROBE=ci/api_probe
if ( cd "$PROBE" && cargo build --quiet ) >/tmp/gate_probe_off.log 2>&1; then
  bad "المسبار بلا العلم نجح — الواجهة مكشوفة في الإنتاج"
else
  if grep -q 'E0425' /tmp/gate_probe_off.log; then ok "بلا العلم: E0425 (الدالة غير موجودة)"
  else bad "بلا العلم: فشل لسبب آخر غير الغياب"; fi
fi
if ( cd "$PROBE" && cargo build --quiet --features with-hooks ) >/tmp/gate_probe_on.log 2>&1; then
  ok "بالعلم: يُصرَّف (ضبط موجب ⇒ الغياب ليس عيبًا في المسبار)"
else bad "بالعلم: لا يُصرَّف — المسبار معطوب لا البوابة"; fi

say "== 3) مواقع الاستدعاء في src/ (يجب أن تكون صفرًا) =="
CALLS=$(grep -rn --include=*.rs 'trust_for_tests(' src/ | grep -vc 'fn trust_for_tests')
# ضبط موجب: النمط يُكشف حين يوجد
printf 'trust_for_tests(&w);\n' > /tmp/pos.rs
POS=$(grep -c 'trust_for_tests(' /tmp/pos.rs)
[ "$CALLS" -eq 0 ] && ok "صفر استدعاء في src/" || bad "$CALLS استدعاء في src/"
[ "$POS" -eq 1 ] || bad "ضبط موجب فشل: النمط لا يُكشف"

say "== 4) العلم غير افتراضي ولا يجرّ تبعيات =="
grep -q '^default = \[\]' Cargo.toml && ok "default = []" || bad "default غير فارغ"
grep -q '^test-hooks = \[\]' Cargo.toml && ok "test-hooks = [] (بلا تبعيات)" || bad "test-hooks غائب أو بتبعيات"

say "== 5) الاختبارات المحمية: لا تصير فارغة بصمت =="
LIST=$(cargo test --quiet --features test-hooks --test s1b_probe --test mutation_lifecycle_safety \
        --test mutation_restore_guard --test v3_invariants --test v3_service_live \
        --test permit2_invariants --test s2_env_policy -- --list 2>/dev/null)
N=$(printf '%s\n' "$LIST" | grep -c ': test$')
EXPECTED=0
for t in s1b_probe mutation_lifecycle_safety mutation_restore_guard v3_invariants v3_service_live permit2_invariants s2_env_policy; do
  C=$(cargo test --quiet --features test-hooks --test "$t" -- --list 2>/dev/null | grep -c ': test$')
  say "     $t: $C"
  [ "$C" -gt 0 ] || bad "$t صار فارغًا بالعلم مفعّلًا"
  EXPECTED=$((EXPECTED + C))
done
[ "$N" -eq "$EXPECTED" ] && [ "$EXPECTED" -ge 20 ] && ok "مجموع الاختبارات المحمية = $EXPECTED (≥20)" \
  || bad "المجموع $EXPECTED غير مطابق أو أقل من الحد"

say "== الخلاصة =="
[ "$FAIL" -eq 0 ] && { say "GATE PASS"; exit 0; } || { say "GATE FAIL"; exit 1; }
