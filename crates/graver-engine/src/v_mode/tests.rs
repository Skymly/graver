use super::{MAX_PAYLOAD, candidates};
use std::collections::HashSet;

#[test]
fn missing_digits_and_sections_emit_only_one_connecting_zero() {
    for (code, regular, financial) in [
        ("10", "十", "壹拾"),
        ("00011", "十一", "壹拾壹"),
        ("19", "十九", "壹拾玖"),
        ("20", "二十", "贰拾"),
        ("110", "一百一十", "壹佰壹拾"),
        ("1010", "一千零一十", "壹仟零壹拾"),
        ("10050", "一万零五十", "壹万零伍拾"),
        ("100000", "十万", "壹拾万"),
        ("100100", "十万零一百", "壹拾万零壹佰"),
        ("10000000", "一千万", "壹仟万"),
        ("100000000", "一亿", "壹亿"),
        ("100000001", "一亿零一", "壹亿零壹"),
        ("100001000", "一亿零一千", "壹亿零壹仟"),
        ("100010001", "一亿零一万零一", "壹亿零壹万零壹"),
        ("110001000", "一亿一千万一千", "壹亿壹仟万壹仟"),
        ("1000000000001", "一万亿零一", "壹万亿零壹"),
    ] {
        let result = candidates(code);
        assert_eq!(&result[..2], [regular, financial], "{code}");
        assert_eq!(result[2], format!("人民币{financial}元整"));
        assert_eq!(result[3], format!("{financial}元整"));
    }
    assert_eq!(candidates("0"), ["零", "人民币零元整", "零元整"]);
    assert_eq!(candidates("0000"), candidates("0"));
}

#[test]
fn exact_yuan_jiao_and_fen_never_round_or_truncate_input() {
    for (code, amount) in [
        ("123.45", "壹佰贰拾叁元肆角伍分"),
        ("0.00", "零元整"),
        ("0.01", "零元零壹分"),
        ("0.1", "零元壹角"),
        ("10.05", "壹拾元零伍分"),
        ("10.00", "壹拾元整"),
        ("1001.50", "壹仟零壹元伍角"),
        ("0010050.06", "壹万零伍拾元零陆分"),
        ("100000001.99", "壹亿零壹元玖角玖分"),
    ] {
        assert_eq!(
            candidates(code),
            [format!("人民币{amount}"), amount.to_owned()],
            "{code}"
        );
    }
    for code in [".", ".2", "12.", "1..2", "12.301", "0.001", "123.0.1"] {
        assert!(candidates(code).is_empty(), "{code}");
    }
}

#[test]
fn calculator_respects_precedence_associativity_and_exact_decimal_values() {
    for (expression, result) in [
        ("(12+3)*4/2", "30"),
        ("3+4*2", "11"),
        ("30-7-8", "15"),
        ("24/3/2", "4"),
        ("-2*(3+4)", "-14"),
        ("-(3-4)", "1"),
        ("1/-8", "-0.125"),
        ("3/(-2)", "-1.5"),
        ("0.1+0.2", "0.3"),
        ("0.1+0.2-0.3", "0"),
        ("1/3*3", "1"),
        ("2/3", "0.6666666666666666667"),
        ("0.0001*0.0001", "0.00000001"),
        ("0.11*100+123.45", "134.45"),
        ("1000-0.25", "999.75"),
        ("1000.25-12.5", "987.75"),
        ("1/9223372036854775807", "0.0000000000000000001"),
        ("9223372036854775807/9223372036854775807", "1"),
        ("-9223372036854775807-1", "-9223372036854775808"),
    ] {
        assert_eq!(
            candidates(expression),
            [result.to_owned(), format!("{expression}={result}")],
            "{expression}"
        );
    }
}

#[test]
fn arithmetic_errors_do_not_offer_partial_or_non_finite_results() {
    for expression in [
        "1/0",
        "1/0.0",
        "1/(2-2)",
        "0/0",
        "2/(0.1+0.2-0.3)",
        "()",
        "(1+2",
        "1+2)",
        "(1)(2)",
        "2(3)",
        "--1",
        "1++2",
        "1**2",
        "1+",
        "1-/2",
        "1.+2",
        "0+1.2.3",
        "2^3",
        "1,000+2",
        "2+3=",
        "1e3",
        "1+ 2",
        "NaN",
        "inf",
        "9223372036854775807+1",
        "9223372036854775807*2",
        "-(-9223372036854775807-1)",
        "(-9223372036854775807-1)/-1",
        "1/9223372036854775807/2",
        "9999999999999999999999999999999999999999+1",
        "0.000000000000000000000000000000000000001+2",
    ] {
        assert!(candidates(expression).is_empty(), "{expression}");
    }
}

#[test]
fn gregorian_dates_take_priority_over_subtraction_even_when_invalid() {
    for (date, value, text) in [
        ("2024.2.29", "2024年2月29日", "二〇二四年二月二十九日"),
        ("2026-12-31", "2026年12月31日", "二〇二六年十二月三十一日"),
        ("2026.01.09", "2026年1月9日", "二〇二六年一月九日"),
        ("2000-02-29", "2000年2月29日", "二〇〇〇年二月二十九日"),
        ("0001.1.1", "0001年1月1日", "〇〇〇一年一月一日"),
        ("9999.10.10", "9999年10月10日", "九九九九年十月十日"),
    ] {
        assert_eq!(candidates(date), [value, text], "{date}");
    }
    for date in [
        "2025.2.29",
        "2026.13.1",
        "2025-02-29",
        "2026-13-01",
        "2026-00-01",
        "2026-02-00",
        "1900-02-29",
        "2100.2.29",
        "2026-04-31",
        "2024.2.30",
        "2024-1-32",
        "0000.1.1",
        "2024-002-29",
        "2024.2.",
        "2024..2",
        "2024--2",
        "2024.2.29.1",
        "2024-02-29-1",
    ] {
        assert!(candidates(date).is_empty(), "{date}");
    }
}

#[test]
fn strict_twenty_four_hour_times_accept_optional_seconds() {
    for (time, value, text) in [
        ("00:00", "00时00分", "零时零分"),
        ("09:05", "09时05分", "九时零五分"),
        ("12:30:05", "12时30分05秒", "十二时三十分零五秒"),
        ("23:59:59", "23时59分59秒", "二十三时五十九分五十九秒"),
    ] {
        assert_eq!(candidates(time), [value, text]);
    }
    for time in [
        "24:00",
        "12:60",
        "12:00:60",
        "23:59:99",
        "1:00",
        "00:0",
        "1:2:3",
        "01:23:4",
        "00:",
        ":01",
        "00::00",
        "12:30:",
        "12:01:02:03",
        "+1:30",
        "01:-1",
        "10:11+2",
    ] {
        assert!(candidates(time).is_empty(), "{time}");
    }
}

#[test]
fn single_digits_offer_distinct_pageable_symbol_groups_before_the_number() {
    for (index, (first, ordinary, financial)) in [
        ("、", "一", "壹"),
        ("①", "二", "贰"),
        ("±", "三", "叁"),
        ("℃", "四", "肆"),
        ("α", "五", "伍"),
        ("→", "六", "陆"),
        ("─", "七", "柒"),
        ("○", "八", "捌"),
        ("※", "九", "玖"),
    ]
    .into_iter()
    .enumerate()
    {
        let result = candidates(&(index + 1).to_string());
        let (symbols, numbers) = result.split_at(result.len() - 2);
        assert_eq!(symbols[0], first);
        assert_eq!(numbers, [ordinary, financial]);
        assert!(symbols.len() > 9);
        assert_eq!(symbols.iter().collect::<HashSet<_>>().len(), symbols.len());
        for item in symbols {
            assert_eq!(item.chars().count(), 1);
            assert!(!item.contains(char::is_control) && !item.contains(char::is_whitespace));
        }
    }
    assert_eq!(candidates("2")[9], "⑩");
    assert_eq!(candidates("10")[0], "十");
}

#[test]
fn input_size_result_size_and_recursion_are_bounded() {
    for code in ["", "v10", "１２３", "1。2", "1\0", "\n2", "1\t", "2＋1"] {
        assert!(candidates(code).is_empty());
    }
    let nested = |n| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    assert_eq!(candidates(&nested(32))[0], "1");
    assert!(candidates(&nested(33)).is_empty());
    assert!(candidates(&"9".repeat(17)).is_empty());
    let longest = format!("{}10", "1+".repeat(63));
    assert_eq!(longest.len(), MAX_PAYLOAD);
    assert_eq!(candidates(&longest)[0], "73");
    assert!(candidates(&format!("-{longest}")).is_empty());
    assert!(candidates(&"0".repeat(1_000_000)).is_empty());
    for input in [longest, "9".repeat(16), format!("{}.99", "9".repeat(16))] {
        let result = candidates(&input);
        assert!(!result.is_empty());
        assert!(
            result
                .iter()
                .all(|s| (1..=512).contains(&s.encode_utf16().count()))
        );
    }
}
