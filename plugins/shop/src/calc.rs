//! Money: what a product costs us, what to sell it for and what is left. `ui/calc.js` does the same sums while a person types;
//! `ui/calc.cases.json` keeps the two equal.
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct Pricing {
    /// Cost times this.
    pub times: f64,
    /// Least profit per piece.
    pub floor: f64,
    /// Prices are rounded up to a multiple of this.
    pub unit: f64,
}

impl Pricing {
    pub fn first(base: &str) -> Self {
        let (floor, unit) = match base {
            "KRW" => (3000.0, 100.0),
            "JPY" => (300.0, 10.0),
            "VND" => (50000.0, 1000.0),
            "CNY" | "TWD" | "HKD" | "THB" | "MXN" => (20.0, 1.0),
            _ => (3.0, 0.1),
        };
        Pricing {
            times: 2.2,
            floor,
            unit,
        }
    }

    pub fn read(v: &Value, base: &str) -> Self {
        let d = Pricing::first(base);
        let n = |k: &str, d: f64| v[k].as_f64().filter(|x| x.is_finite()).unwrap_or(d);
        Pricing {
            times: n("times", d.times).max(0.0),
            floor: n("floor", d.floor).max(0.0),
            unit: Some(n("unit", d.unit)).filter(|u| *u > 0.0).unwrap_or(d.unit),
        }
    }

    pub fn json(&self) -> Value {
        json!({ "times": self.times, "floor": self.floor, "unit": self.unit })
    }
}

fn clean(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

/// One piece in the base currency. `price`, `extra` and `local` are in the supplier's currency.
pub fn unit_cost(price: f64, extra: f64, local: f64, intl: f64, rate: f64) -> f64 {
    clean((price + extra + local) * rate + intl)
}

pub fn round_up(v: f64, unit: f64) -> f64 {
    clean((v / unit - 1e-6).ceil() * unit)
}

/// `fee`: what the shop keeps, in percent.
pub fn price_for(cost: f64, p: &Pricing, fee: f64) -> f64 {
    let keep = (1.0 - fee / 100.0).max(0.01);
    round_up((cost * p.times).max((cost + p.floor) / keep), p.unit)
}

pub fn margin(price: f64, cost: f64, fee: f64) -> f64 {
    clean(price - cost - price * fee / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_shared_cases() {
        let cases: Value = serde_json::from_str(include_str!("../ui/calc.cases.json")).unwrap();
        for c in cases.as_array().unwrap() {
            let n = |k: &str| c[k].as_f64().unwrap_or(0.0);
            let cost = unit_cost(n("price"), n("extra"), n("local"), n("intl"), n("rate"));
            assert_eq!(cost, n("cost"), "{c}");
            let p = Pricing {
                times: n("times"),
                floor: n("floor"),
                unit: n("unit"),
            };
            assert_eq!(price_for(cost, &p, n("fee")), n("sell"), "{c}");
            assert_eq!(margin(n("sell"), cost, n("fee")), n("net"), "{c}");
        }
    }
}
