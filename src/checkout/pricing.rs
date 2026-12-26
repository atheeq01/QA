use serde::{Deserialize, Serialize};

pub const MAX_SUBTOTAL_MINOR: i64 = 10_000_000;
pub const MAX_QUANTITY: u32 = 1_000;
pub const COUPON_MIN_SUBTOTAL_MINOR: i64 = 2_000;
pub const FREE_SHIPPING_THRESHOLD_MINOR: i64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Cart {
    pub subtotal_minor: i64,
    pub quantity: u32,
    pub member: bool,
    pub coupon: bool,
    pub express: bool,
    pub zone: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Quote {
    pub discount_minor: i64,
    pub shipping_minor: i64,
    pub tax_minor: i64,
    pub total_minor: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mutation {
    AllowZeroSubtotal,
    AllowZeroQuantity,
    AllowZoneZero,
    IgnoreMaxSubtotal,
    BulkThresholdOffByOne,
    SmallBulkWrongRate,
    MemberWrongRate,
    CouponIgnoresMinSubtotal,
    CouponThresholdOffByOne,
    DiscountCapTooHigh,
    NoDiscountCap,
    DiscountRoundedUp,
    Zone2WrongShipping,
    Zone3WrongShipping,
    ExpressWrongSurcharge,
    FreeShippingAppliesToExpress,
    FreeShippingAppliesToZone3,
    FreeShippingUsesRawSubtotal,
    FreeShippingThresholdOffByOne,
    TaxExcludesShipping,
    TaxUsesRawSubtotal,
    Zone1WrongTaxRate,
    Zone3WrongTaxRate,
    TotalIgnoresDiscount,
}

pub const MUTATIONS: &[Mutation] = &[
    Mutation::AllowZeroSubtotal,
    Mutation::AllowZeroQuantity,
    Mutation::AllowZoneZero,
    Mutation::IgnoreMaxSubtotal,
    Mutation::BulkThresholdOffByOne,
    Mutation::SmallBulkWrongRate,
    Mutation::MemberWrongRate,
    Mutation::CouponIgnoresMinSubtotal,
    Mutation::CouponThresholdOffByOne,
    Mutation::DiscountCapTooHigh,
    Mutation::NoDiscountCap,
    Mutation::DiscountRoundedUp,
    Mutation::Zone2WrongShipping,
    Mutation::Zone3WrongShipping,
    Mutation::ExpressWrongSurcharge,
    Mutation::FreeShippingAppliesToExpress,
    Mutation::FreeShippingAppliesToZone3,
    Mutation::FreeShippingUsesRawSubtotal,
    Mutation::FreeShippingThresholdOffByOne,
    Mutation::TaxExcludesShipping,
    Mutation::TaxUsesRawSubtotal,
    Mutation::Zone1WrongTaxRate,
    Mutation::Zone3WrongTaxRate,
    Mutation::TotalIgnoresDiscount,
];

impl Mutation {
    pub const fn id(self) -> &'static str {
        match self {
            Self::AllowZeroSubtotal => "M01",
            Self::AllowZeroQuantity => "M02",
            Self::AllowZoneZero => "M03",
            Self::IgnoreMaxSubtotal => "M04",
            Self::BulkThresholdOffByOne => "M05",
            Self::SmallBulkWrongRate => "M06",
            Self::MemberWrongRate => "M07",
            Self::CouponIgnoresMinSubtotal => "M08",
            Self::CouponThresholdOffByOne => "M09",
            Self::DiscountCapTooHigh => "M10",
            Self::NoDiscountCap => "M11",
            Self::DiscountRoundedUp => "M12",
            Self::Zone2WrongShipping => "M13",
            Self::Zone3WrongShipping => "M14",
            Self::ExpressWrongSurcharge => "M15",
            Self::FreeShippingAppliesToExpress => "M16",
            Self::FreeShippingAppliesToZone3 => "M17",
            Self::FreeShippingUsesRawSubtotal => "M18",
            Self::FreeShippingThresholdOffByOne => "M19",
            Self::TaxExcludesShipping => "M20",
            Self::TaxUsesRawSubtotal => "M21",
            Self::Zone1WrongTaxRate => "M22",
            Self::Zone3WrongTaxRate => "M23",
            Self::TotalIgnoresDiscount => "M24",
        }
    }
}

fn validate(cart: &Cart, m: Option<Mutation>) -> Result<(), String> {
    if cart.subtotal_minor > MAX_SUBTOTAL_MINOR + 1 {
        return Err("subtotal_minor exceeds the synthetic fixture bound".into());
    }
    let min_sub = if m == Some(Mutation::AllowZeroSubtotal) {
        0
    } else {
        1
    };
    if cart.subtotal_minor < min_sub {
        return Err("subtotal_minor must be positive".into());
    }
    if m != Some(Mutation::IgnoreMaxSubtotal) && cart.subtotal_minor > MAX_SUBTOTAL_MINOR {
        return Err("subtotal_minor exceeds maximum".into());
    }
    let min_qty = if m == Some(Mutation::AllowZeroQuantity) {
        0
    } else {
        1
    };
    if cart.quantity < min_qty || cart.quantity > MAX_QUANTITY {
        return Err("quantity out of bounds".into());
    }
    let min_zone = if m == Some(Mutation::AllowZoneZero) {
        0
    } else {
        1
    };
    if !(min_zone..=3).contains(&cart.zone) {
        return Err("zone must be 1, 2, or 3".into());
    }
    Ok(())
}

fn discount_rate(cart: &Cart, m: Option<Mutation>) -> i64 {
    let mut rate = 0;
    let bulk_hit = if m == Some(Mutation::BulkThresholdOffByOne) {
        cart.quantity > 10
    } else {
        cart.quantity >= 10
    };
    if bulk_hit {
        rate += 5;
    } else if cart.quantity >= 5 {
        rate += if m == Some(Mutation::SmallBulkWrongRate) {
            3
        } else {
            2
        };
    }
    if cart.member {
        rate += if m == Some(Mutation::MemberWrongRate) {
            10
        } else {
            5
        };
    }
    let coupon_ok = match m {
        Some(Mutation::CouponIgnoresMinSubtotal) => true,
        Some(Mutation::CouponThresholdOffByOne) => cart.subtotal_minor > COUPON_MIN_SUBTOTAL_MINOR,
        _ => cart.subtotal_minor >= COUPON_MIN_SUBTOTAL_MINOR,
    };
    if cart.coupon && coupon_ok {
        rate += 10;
    }
    match m {
        Some(Mutation::DiscountCapTooHigh) => rate.min(10),
        Some(Mutation::NoDiscountCap) => rate,
        _ => rate.min(15),
    }
}

fn shipping_minor(cart: &Cart, discounted_subtotal: i64, m: Option<Mutation>) -> i64 {
    let free_sub = if m == Some(Mutation::FreeShippingUsesRawSubtotal) {
        cart.subtotal_minor
    } else {
        discounted_subtotal
    };
    let meets_threshold = if m == Some(Mutation::FreeShippingThresholdOffByOne) {
        free_sub > FREE_SHIPPING_THRESHOLD_MINOR
    } else {
        free_sub >= FREE_SHIPPING_THRESHOLD_MINOR
    };
    let express_blocks = m != Some(Mutation::FreeShippingAppliesToExpress) && cart.express;
    let zone3_blocks = m != Some(Mutation::FreeShippingAppliesToZone3) && cart.zone == 3;
    if meets_threshold && !express_blocks && !zone3_blocks {
        return 0;
    }
    let base = match cart.zone {
        1 => 500,
        2 => {
            if m == Some(Mutation::Zone2WrongShipping) {
                1000
            } else {
                1200
            }
        }
        _ => {
            if m == Some(Mutation::Zone3WrongShipping) {
                2000
            } else {
                2500
            }
        }
    };
    let express_fee = if cart.express {
        if m == Some(Mutation::ExpressWrongSurcharge) {
            1500
        } else {
            1000
        }
    } else {
        0
    };
    base + express_fee
}

pub fn price(cart: &Cart, mutation: Option<Mutation>) -> Result<Quote, String> {
    validate(cart, mutation)?;
    let rate = discount_rate(cart, mutation);
    let discount_minor = if mutation == Some(Mutation::DiscountRoundedUp) {
        (cart.subtotal_minor * rate + 99) / 100
    } else {
        (cart.subtotal_minor * rate) / 100
    };
    let discounted = cart.subtotal_minor - discount_minor;
    let shipping_minor = shipping_minor(cart, discounted, mutation);
    let tax_rate = match cart.zone {
        1 => {
            if mutation == Some(Mutation::Zone1WrongTaxRate) {
                7
            } else {
                8
            }
        }
        2 => 10,
        _ => {
            if mutation == Some(Mutation::Zone3WrongTaxRate) {
                10
            } else {
                12
            }
        }
    };
    let taxable = match mutation {
        Some(Mutation::TaxExcludesShipping) => discounted,
        Some(Mutation::TaxUsesRawSubtotal) => cart.subtotal_minor + shipping_minor,
        _ => discounted + shipping_minor,
    };
    let tax_minor = (taxable * tax_rate) / 100;
    let total_base = if mutation == Some(Mutation::TotalIgnoresDiscount) {
        cart.subtotal_minor
    } else {
        discounted
    };
    Ok(Quote {
        discount_minor,
        shipping_minor,
        tax_minor,
        total_minor: total_base + shipping_minor + tax_minor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_cart() -> Cart {
        Cart {
            subtotal_minor: 1000,
            quantity: 1,
            member: false,
            coupon: false,
            express: false,
            zone: 1,
        }
    }

    #[test]
    fn positive_standard_and_capped_quotes() {
        assert_eq!(
            price(&base_cart(), None),
            Ok(Quote {
                discount_minor: 0,
                shipping_minor: 500,
                tax_minor: 120,
                total_minor: 1620
            })
        );
        let capped = Cart {
            subtotal_minor: 12000,
            quantity: 10,
            member: true,
            coupon: true,
            express: false,
            zone: 1,
        };
        assert_eq!(
            price(&capped, None),
            Ok(Quote {
                discount_minor: 1800,
                shipping_minor: 0,
                tax_minor: 816,
                total_minor: 11016
            })
        );
        let express_z2 = Cart {
            subtotal_minor: 2000,
            quantity: 5,
            member: false,
            coupon: true,
            express: true,
            zone: 2,
        };
        assert_eq!(
            price(&express_z2, None),
            Ok(Quote {
                discount_minor: 240,
                shipping_minor: 2200,
                tax_minor: 396,
                total_minor: 4356
            })
        );
    }

    #[test]
    fn negative_validation_errors() {
        assert!(
            price(
                &Cart {
                    subtotal_minor: 0,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
        assert!(
            price(
                &Cart {
                    subtotal_minor: MAX_SUBTOTAL_MINOR + 1,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
        assert!(
            price(
                &Cart {
                    quantity: 0,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
        assert!(
            price(
                &Cart {
                    quantity: MAX_QUANTITY + 1,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
        assert!(
            price(
                &Cart {
                    zone: 0,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
        assert!(
            price(
                &Cart {
                    zone: 4,
                    ..base_cart()
                },
                None
            )
            .is_err()
        );
    }

    #[test]
    fn mutants_have_unique_ids_and_are_non_equivalent() {
        assert!(MUTATIONS.len() >= 20);
        let probes = super::super::oracle::boundary_corpus();
        for (i, &m) in MUTATIONS.iter().enumerate() {
            assert!(MUTATIONS[..i].iter().all(|other| other.id() != m.id()));
            assert!(
                probes.iter().any(|c| price(c, Some(m)) != price(c, None)),
                "equivalent: {}",
                m.id()
            );
        }
    }
}
