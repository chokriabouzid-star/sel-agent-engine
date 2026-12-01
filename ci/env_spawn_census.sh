#!/usr/bin/env bash
# W1‑S2 / ش‑1 — جرد آلي لمواضع إنشاء العمليات. المصدر الوحيد للعدد هو هذا السكربت.
# المخرج: 0 = الجرد سليم (لا موضع خارج السياسة) · 1 = خرق.
set -uo pipefail
FAIL=0
say() { printf '%s\n' "$*"; }

# 1) الجرد الخام: كل أنماط إنشاء عملية في src/ (بما فيها service ومسارات الإنهاء)
RAW=$(grep -rn --include=*.rs -E 'Command::new\(' src/ | grep -v 'src/executor/env_policy.rs' || true)
RAWN=$(printf '%s' "$RAW" | grep -c . || true)
say "== 1) جرد مواضع Command::new خارج env_policy.rs: $RAWN =="
if [ "$RAWN" -eq 0 ]; then say "  ✅ صفر موضع خارج السياسة"; else say "  ❌ $RAWN موضعًا خارج السياسة"; printf '%s\n' "$RAW"; FAIL=1; fi

# 2) ضبط موجب: النمط يُكشف حين يوجد (وإلا فالجرد جوفاء)
printf 'let c = std::process::Command::new("git");\n' > /tmp/s2_census_pos.rs
POS=$(grep -c 'Command::new(' /tmp/s2_census_pos.rs)
[ "$POS" -eq 1 ] && say "  ✅ ضبط موجب: النمط يُكشف (1)" || { say "  ❌ ضبط موجب فشل"; FAIL=1; }

# 3) عدّاد الطريق المسموح: استدعاءات السياسة في src/ (يجب أن تكون > 0)
POL=$(grep -rn --include=*.rs -E 'env_policy::(std_cmd|tokio_cmd)\(' src/ | grep -v 'src/executor/env_policy.rs' | wc -l)
say "== 2) مواضع الإنشاء عبر السياسة: $POL =="
[ "$POL" -ge 1 ] && say "  ✅ > 0" || { say "  ❌ صفر — السياسة غير مستخدمة"; FAIL=1; }

# 4) مسارات الإشراف/الإنهاء موجودة وتمرّ بالسياسة
for f in src/executor/core.rs src/executor/process.rs; do
  if grep -q 'env_policy::tokio_cmd' "$f"; then say "  ✅ $f يمرّ بالسياسة"; else say "  ⚠ $f لا ينشئ عمليات مباشرة (يستقبل Command مطبَّقًا)"; fi
done

say "== الخلاصة =="
if [ "$FAIL" -eq 0 ]; then say "CENSUS OK (spawn sites outside policy = 0 · via policy = $POL)"; exit 0; else say "CENSUS FAIL"; exit 1; fi
