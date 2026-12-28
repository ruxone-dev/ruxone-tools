#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Self-test of export.py: the fixtures export to C and Rust that compile
# warning-free and hold the known bytes, and damaged files are refused.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 -I "$here/export.py" c "$here"/*.txt >"$work/fixtures.h"
python3 -I "$here/export.py" c --prefix gip.led "$here/gip.txt" >"$work/led.h"
python3 -I "$here/export.py" rust "$here"/*.txt >"$work/fixtures.rs"

cat >"$work/test.c" <<'C'
#include <stdio.h>
#include <string.h>
#include "fixtures.h"

static int find(const char *id, const struct fx_case **out)
{
	for (size_t i = 0; i < sizeof(fx_cases) / sizeof(fx_cases[0]); i++)
		if (!strcmp(fx_cases[i]->id, id)) {
			*out = fx_cases[i];
			return 1;
		}
	return 0;
}

int main(void)
{
	static const u8 led[] = { 0x0a, 0x20, 0x03, 0x03, 0x00, 0x01, 0x14 };
	const struct fx_case *c;
	const struct fx_step *s = &fx_gip_led_on.steps[0];

	if (s->op != FX_HOST || s->len != sizeof(led) || memcmp(s->data, led, sizeof(led)))
		return 1;
	if (!find("input.series-s.share", &c))
		return 2;
	for (size_t i = 0; i < c->n_steps; i++)
		if (c->steps[i].op == FX_EVENT && c->steps[i].a == 1 &&
		    c->steps[i].b == 0xa7 && c->steps[i].value == 1)
			goto event_ok;
	return 3;
event_ok:
	if (!find("mt76.led-on", &c) || c->steps[0].op != FX_MCU || c->steps[0].a != 0x10)
		return 4;
	puts("c ok");
	return 0;
}
C
cc -std=c11 -Wall -Wextra -Werror -o "$work/test-c" "$work/test.c"
"$work/test-c"
printf '#include "led.h"\nint main(void) { return fx_cases[0] != &fx_gip_led_on; }\n' >"$work/led.c"
cc -std=c11 -Wall -Wextra -Werror -I"$work" -o "$work/led" "$work/led.c"
"$work/led"

cat >"$work/test.rs" <<'RS'
//! Self-test of the generated module.
#[path = "fixtures.rs"]
mod fixtures;
use fixtures::*;

#[test]
fn led_on() {
    let s = GIP_LED_ON.steps[0];
    assert_eq!(s.op, Op::Host);
    assert_eq!(s.data, [0x0a, 0x20, 0x03, 0x03, 0x00, 0x01, 0x14]);
}

#[test]
fn every_case_listed() {
    assert!(CASES.iter().any(|c| c.id == "auth.exchange"));
    assert!(CASES.iter().all(|c| !c.steps.is_empty()));
}
RS
rustc --edition 2024 --test -D warnings -W unreachable_pub -W missing_docs -o "$work/test-rs" "$work/test.rs"
"$work/test-rs" -q

fail=0
expect_refused() {
	if python3 -I "$here/export.py" c "$1" >/dev/null 2>&1; then
		echo "accepted: $2" >&2
		fail=1
	fi
}
printf 'format 1\ncase a\nhost 0\n' >"$work/bad1.txt"
expect_refused "$work/bad1.txt" "odd hex"
printf 'format 1\ncase a\nhost 0A\n' >"$work/bad2.txt"
expect_refused "$work/bad2.txt" "upper-case hex"
printf 'format 2\ncase a\nhost 00\n' >"$work/bad3.txt"
expect_refused "$work/bad3.txt" "unknown format"
printf 'format 1\ncase a\ncase a\n' >"$work/bad4.txt"
expect_refused "$work/bad4.txt" "duplicate id"
printf 'format 1\ncase a\nfoo 00\n' >"$work/bad5.txt"
expect_refused "$work/bad5.txt" "unknown keyword"
printf 'format 1\ncase a\nwrite 0x10\n' >"$work/bad6.txt"
expect_refused "$work/bad6.txt" "short write line"
printf 'format x\ncase a\n' >"$work/bad7.txt"
expect_refused "$work/bad7.txt" "non-numeric format"
printf 'format 1\ncase a.b\nhost 00\ncase a-b\nhost 00\n' >"$work/bad8.txt"
expect_refused "$work/bad8.txt" "colliding names"
printf 'format 1\ncase x\nhost 00\ncase x.0\nhost 00\n' >"$work/bad9.txt"
expect_refused "$work/bad9.txt" "case name equal to a step array"
# Two headers with their own guards in one test.
python3 -I "$here/export.py" c --guard FX_A_H --prefix gip.led-on "$here/gip.txt" >"$work/a.h"
if python3 -I "$here/export.py" c --guard 'bad guard' "$here/gip.txt" >/dev/null 2>&1; then
	echo "accepted: bad guard" >&2
	fail=1
fi
exit "$fail"
