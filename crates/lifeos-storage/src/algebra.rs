//! Half-open interval `[start, end)` algebra matching the Phase 4 reference semantics.

pub fn union(ranges: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut sorted: Vec<(i64, i64)> = ranges.iter().copied().filter(|(a, b)| b > a).collect();
    sorted.sort_unstable();
    let mut out: Vec<(i64, i64)> = Vec::with_capacity(sorted.len());
    for (a, b) in sorted {
        if let Some(last) = out.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b);
            continue;
        }
        out.push((a, b));
    }
    out
}

pub fn intersection(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let ua = union(a);
    let ub = union(b);
    let mut i = 0;
    let mut j = 0;
    let mut result = Vec::new();
    while i < ua.len() && j < ub.len() {
        let lo = ua[i].0.max(ub[j].0);
        let hi = ua[i].1.min(ub[j].1);
        if hi > lo {
            result.push((lo, hi));
        }
        if ua[i].1 < ub[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    result
}

pub fn subtract(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut out = union(a);
    for (lo, hi) in union(b) {
        let mut nxt = Vec::with_capacity(out.len());
        for (x, y) in out {
            if hi <= x || lo >= y {
                nxt.push((x, y));
            } else {
                if x < lo {
                    nxt.push((x, lo));
                }
                if hi < y {
                    nxt.push((hi, y));
                }
            }
        }
        out = nxt;
    }
    out
}

pub fn total_duration_ms(ranges: &[(i64, i64)]) -> i64 {
    union(ranges).into_iter().map(|(a, b)| b - a).sum()
}
