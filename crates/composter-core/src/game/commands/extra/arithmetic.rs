//! Arithmetic shared by /compute and /data ... set compute. Use the provider's
//! own precision at each node, not a final f64-to-i32 saturation of the tree.

pub(super) fn to_int(n: i64) -> Result<f64, String> {
    i32::try_from(n)
        .map(f64::from)
        .map_err(|_| format!("Value {n} can't be safely converted to int"))
}

fn exact(n: Option<i32>) -> Result<f64, String> {
    n.map(f64::from)
        .ok_or_else(|| "integer overflow".to_owned())
}

pub(super) fn unary(op: &str, a: f64, float: bool) -> Result<f64, String> {
    match (float, op) {
        (true, "abs") => Ok(a.abs()),
        (true, "negate") => Ok(-a),
        (false, "abs") => exact((a as i32).checked_abs()),
        (false, "negate") => exact((a as i32).checked_neg()),
        _ => Err(format!("unsupported unary operation {op}")),
    }
}

pub(super) fn binary(op: &str, a: f64, b: f64, float: bool) -> Result<f64, String> {
    if float {
        let (a, b) = (a as f32, b as f32);
        let value = match op {
            "div" => a / b,
            "sub" => a - b,
            "mod" => a % b,
            "pow" if a == 0.0 && b == 0.0 => f32::NAN,
            "pow" => f64::from(a).powf(f64::from(b)) as f32,
            _ => return Err(format!("unsupported float operation {op}")),
        };
        return Ok(f64::from(value));
    }
    let (a, b) = (a as i32, b as i32);
    match op {
        "sub" => exact(a.checked_sub(b)),
        "pow" if a == 0 && b == 0 => Err("Result of 0 to the power of 0 is undefined".to_owned()),
        "pow" if b < 0 => Err("negative exponent".to_owned()),
        "pow" => exact(a.checked_pow(b as u32)),
        "div" | "floor_div" | "mod" | "floor_mod" if b == 0 => Err("/ by zero".to_owned()),
        // Java int division truncates toward zero; MIN_VALUE/-1 wraps for
        // ordinary / and % but throws for Math.floorDivExact.
        "div" => Ok(f64::from(a.wrapping_div(b))),
        "mod" => Ok(f64::from(a.wrapping_rem(b))),
        "floor_div" | "floor_mod" => {
            let rem = a.wrapping_rem(b);
            let adjust = rem != 0 && (a ^ b) < 0;
            if op == "floor_mod" {
                Ok(f64::from(if adjust { rem + b } else { rem }))
            } else {
                exact(a.checked_div(b).map(|q| q - i32::from(adjust)))
            }
        }
        _ => Err(format!("unsupported integer operation {op}")),
    }
}

pub(super) fn reduce(op: &str, values: &[f64], float: bool) -> Result<f64, String> {
    if values.is_empty() {
        return Err("inputs must not be empty".to_owned());
    }
    if float {
        let mut v = values.iter().map(|&n| n as f32);
        let value = match op {
            "add" => v.sum(),
            "avg" => v.sum::<f32>() / values.len() as f32,
            "mul" => v.product(),
            "min" | "max" if v.any(|a| a.is_nan()) => f32::NAN,
            "min" => values.iter().fold(f32::MAX, |a, &b| a.min(b as f32)),
            "max" => values.iter().fold(-f32::MAX, |a, &b| a.max(b as f32)),
            _ => return Err(format!("unsupported float operation {op}")),
        };
        return Ok(f64::from(value));
    }
    let v = values.iter().map(|&n| i64::from(n as i32));
    let value = match op {
        "add" => v.fold(0, i64::wrapping_add),
        "avg" => v.fold(0, i64::wrapping_add) / values.len() as i64,
        "mul" => v.fold(1, i64::wrapping_mul),
        "min" => v.min().unwrap_or_default(),
        "max" => v.max().unwrap_or_default(),
        _ => return Err(format!("unsupported integer operation {op}")),
    };
    to_int(value)
}
