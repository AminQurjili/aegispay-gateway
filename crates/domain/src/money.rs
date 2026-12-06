//! Strongly typed ISO 4217 currencies and integer minor-unit financial primitives.
//!
//! Floating-point arithmetic is strictly forbidden across all monetary calculations.

use std::fmt;
use std::num::NonZeroI64;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Supported ISO 4217 currencies for Phase 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Currency {
    /// United States Dollar (2 decimal places).
    USD,
    /// Euro (2 decimal places).
    EUR,
    /// British Pound Sterling (2 decimal places).
    GBP,
    /// United Arab Emirates Dirham (2 decimal places).
    AED,
    /// Kuwaiti Dinar (3 decimal places).
    KWD,
    /// Japanese Yen (0 decimal places).
    JPY,
}

impl Currency {
    /// Returns the number of minor-unit decimal places defined by ISO 4217.
    #[must_use]
    pub const fn minor_unit_exponent(&self) -> u8 {
        match self {
            Self::USD | Self::EUR | Self::GBP | Self::AED => 2,
            Self::KWD => 3,
            Self::JPY => 0,
        }
    }

    /// Returns the canonical 3-letter uppercase ISO 4217 code.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::USD => "USD",
            Self::EUR => "EUR",
            Self::GBP => "GBP",
            Self::AED => "AED",
            Self::KWD => "KWD",
            Self::JPY => "JPY",
        }
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Currency {
    type Err = MoneyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "USD" => Ok(Self::USD),
            "EUR" => Ok(Self::EUR),
            "GBP" => Ok(Self::GBP),
            "AED" => Ok(Self::AED),
            "KWD" => Ok(Self::KWD),
            "JPY" => Ok(Self::JPY),
            _ => Err(MoneyError::UnsupportedCurrency(s.to_owned())),
        }
    }
}

/// Errors produced by monetary validation and arithmetic operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MoneyError {
    /// Attempted to construct a strictly positive amount with a zero or negative integer.
    #[error("amount must be strictly positive, got {0}")]
    MustBePositive(i64),
    /// Attempted to construct a non-negative amount with a negative integer.
    #[error("amount must be non-negative, got {0}")]
    MustBeNonNegative(i64),
    /// Integer addition or multiplication exceeded `i64::MAX`.
    #[error("monetary arithmetic overflow")]
    Overflow,
    /// Subtraction would yield a negative value for an unsigned minor-unit type.
    #[error("monetary arithmetic underflow")]
    Underflow,
    /// Attempted arithmetic across two different ISO 4217 currencies.
    #[error("currency mismatch: cannot combine {left} and {right}")]
    CurrencyMismatch {
        /// Left-hand currency.
        left: Currency,
        /// Right-hand currency.
        right: Currency,
    },
    /// Unrecognized or unsupported ISO 4217 currency code.
    #[error("unsupported currency code: {0}")]
    UnsupportedCurrency(String),
}

/// Strictly positive integer minor units (`> 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct PositiveMinorUnits(NonZeroI64);

impl PositiveMinorUnits {
    /// Validates and wraps a strictly positive minor-unit amount.
    pub fn new(amount: i64) -> Result<Self, MoneyError> {
        if amount <= 0 {
            return Err(MoneyError::MustBePositive(amount));
        }
        NonZeroI64::new(amount)
            .map(Self)
            .ok_or(MoneyError::MustBePositive(amount))
    }

    /// Returns the underlying `i64` minor-unit value.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0.get()
    }

    /// Returns the underlying `NonZeroI64`.
    #[must_use]
    pub const fn as_non_zero(self) -> NonZeroI64 {
        self.0
    }

    /// Widens this strictly positive amount into [`NonNegativeMinorUnits`].
    #[must_use]
    pub const fn as_non_negative(self) -> NonNegativeMinorUnits {
        NonNegativeMinorUnits(self.0.get())
    }

    /// Widens this strictly positive amount into [`SignedMinorUnits`].
    #[must_use]
    pub const fn as_signed(self) -> SignedMinorUnits {
        SignedMinorUnits(self.0.get())
    }

    /// Checked addition of two positive minor-unit amounts.
    pub fn checked_add(self, rhs: Self) -> Result<Self, MoneyError> {
        let sum = self
            .0
            .get()
            .checked_add(rhs.0.get())
            .ok_or(MoneyError::Overflow)?;
        Self::new(sum)
    }

    /// Checked addition of a non-negative amount onto a positive amount.
    pub fn checked_add_non_negative(self, rhs: NonNegativeMinorUnits) -> Result<Self, MoneyError> {
        let sum = self
            .0
            .get()
            .checked_add(rhs.get())
            .ok_or(MoneyError::Overflow)?;
        Self::new(sum)
    }

    /// Checked subtraction yielding [`NonNegativeMinorUnits`] or [`MoneyError::Underflow`].
    pub fn checked_sub(self, rhs: Self) -> Result<NonNegativeMinorUnits, MoneyError> {
        let diff = self
            .0
            .get()
            .checked_sub(rhs.0.get())
            .ok_or(MoneyError::Underflow)?;
        if diff < 0 {
            return Err(MoneyError::Underflow);
        }
        Ok(NonNegativeMinorUnits(diff))
    }
}

impl TryFrom<i64> for PositiveMinorUnits {
    type Error = MoneyError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PositiveMinorUnits> for i64 {
    fn from(value: PositiveMinorUnits) -> Self {
        value.get()
    }
}

impl fmt::Display for PositiveMinorUnits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl<'de> Deserialize<'de> for PositiveMinorUnits {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = i64::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

/// Non-negative integer minor units (`>= 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct NonNegativeMinorUnits(i64);

impl NonNegativeMinorUnits {
    /// Zero minor units.
    pub const ZERO: Self = Self(0);

    /// Validates and wraps a non-negative minor-unit amount.
    pub const fn new(amount: i64) -> Result<Self, MoneyError> {
        if amount < 0 {
            return Err(MoneyError::MustBeNonNegative(amount));
        }
        Ok(Self(amount))
    }

    /// Returns the underlying `i64` minor-unit value.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    /// Attempts to narrow this value into [`PositiveMinorUnits`].
    pub fn into_positive(self) -> Result<PositiveMinorUnits, MoneyError> {
        PositiveMinorUnits::new(self.0)
    }

    /// Widens this non-negative amount into [`SignedMinorUnits`].
    #[must_use]
    pub const fn as_signed(self) -> SignedMinorUnits {
        SignedMinorUnits(self.0)
    }

    /// Checked addition of two non-negative amounts.
    pub fn checked_add(self, rhs: Self) -> Result<Self, MoneyError> {
        let sum = self.0.checked_add(rhs.0).ok_or(MoneyError::Overflow)?;
        Self::new(sum)
    }

    /// Checked subtraction of two non-negative amounts.
    pub fn checked_sub(self, rhs: Self) -> Result<Self, MoneyError> {
        let diff = self.0.checked_sub(rhs.0).ok_or(MoneyError::Underflow)?;
        if diff < 0 {
            return Err(MoneyError::Underflow);
        }
        Ok(Self(diff))
    }
}

impl Default for NonNegativeMinorUnits {
    fn default() -> Self {
        Self::ZERO
    }
}

impl TryFrom<i64> for NonNegativeMinorUnits {
    type Error = MoneyError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<NonNegativeMinorUnits> for i64 {
    fn from(value: NonNegativeMinorUnits) -> Self {
        value.0
    }
}

impl From<PositiveMinorUnits> for NonNegativeMinorUnits {
    fn from(value: PositiveMinorUnits) -> Self {
        value.as_non_negative()
    }
}

impl fmt::Display for NonNegativeMinorUnits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl<'de> Deserialize<'de> for NonNegativeMinorUnits {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = i64::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

/// Signed integer minor units for ledger balance deltas and trial-balance variance checks.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SignedMinorUnits(i64);

impl SignedMinorUnits {
    /// Zero minor units.
    pub const ZERO: Self = Self(0);

    /// Constructs a signed minor-unit value.
    #[must_use]
    pub const fn new(amount: i64) -> Self {
        Self(amount)
    }

    /// Returns the underlying `i64` minor-unit value.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    /// Checked addition of two signed minor-unit values.
    pub fn checked_add(self, rhs: Self) -> Result<Self, MoneyError> {
        self.0
            .checked_add(rhs.0)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }

    /// Checked subtraction of two signed minor-unit values.
    pub fn checked_sub(self, rhs: Self) -> Result<Self, MoneyError> {
        self.0
            .checked_sub(rhs.0)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }

    /// Checked negation.
    pub fn checked_neg(self) -> Result<Self, MoneyError> {
        self.0.checked_neg().map(Self).ok_or(MoneyError::Overflow)
    }
}

impl From<i64> for SignedMinorUnits {
    fn from(value: i64) -> Self {
        Self(value)
    }
}

impl From<SignedMinorUnits> for i64 {
    fn from(value: SignedMinorUnits) -> Self {
        value.0
    }
}

impl From<PositiveMinorUnits> for SignedMinorUnits {
    fn from(value: PositiveMinorUnits) -> Self {
        value.as_signed()
    }
}

impl From<NonNegativeMinorUnits> for SignedMinorUnits {
    fn from(value: NonNegativeMinorUnits) -> Self {
        value.as_signed()
    }
}

impl fmt::Display for SignedMinorUnits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Non-negative monetary value paired with an explicit ISO 4217 [`Currency`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    /// Non-negative amount in minor units.
    pub amount: NonNegativeMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
}

impl Money {
    /// Creates a new [`Money`] value.
    #[must_use]
    pub const fn new(amount: NonNegativeMinorUnits, currency: Currency) -> Self {
        Self { amount, currency }
    }

    /// Returns a zero amount in the specified currency.
    #[must_use]
    pub const fn zero(currency: Currency) -> Self {
        Self {
            amount: NonNegativeMinorUnits::ZERO,
            currency,
        }
    }

    /// Checked addition ensuring matching currencies and no integer overflow.
    pub fn checked_add(self, rhs: Self) -> Result<Self, MoneyError> {
        if self.currency != rhs.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: rhs.currency,
            });
        }
        let amount = self.amount.checked_add(rhs.amount)?;
        Ok(Self {
            amount,
            currency: self.currency,
        })
    }

    /// Checked subtraction ensuring matching currencies and no underflow.
    pub fn checked_sub(self, rhs: Self) -> Result<Self, MoneyError> {
        if self.currency != rhs.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: rhs.currency,
            });
        }
        let amount = self.amount.checked_sub(rhs.amount)?;
        Ok(Self {
            amount,
            currency: self.currency,
        })
    }
}

/// Strictly positive monetary value paired with an explicit ISO 4217 [`Currency`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositiveMoney {
    /// Strictly positive amount in minor units.
    pub amount: PositiveMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
}

impl PositiveMoney {
    /// Creates a new [`PositiveMoney`] value.
    #[must_use]
    pub const fn new(amount: PositiveMinorUnits, currency: Currency) -> Self {
        Self { amount, currency }
    }

    /// Widens this value into [`Money`].
    #[must_use]
    pub const fn as_money(self) -> Money {
        Money {
            amount: self.amount.as_non_negative(),
            currency: self.currency,
        }
    }

    /// Checked addition ensuring matching currencies and no integer overflow.
    pub fn checked_add(self, rhs: Self) -> Result<Self, MoneyError> {
        if self.currency != rhs.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: rhs.currency,
            });
        }
        let amount = self.amount.checked_add(rhs.amount)?;
        Ok(Self {
            amount,
            currency: self.currency,
        })
    }

    /// Checked subtraction ensuring matching currencies and non-negative remainder.
    pub fn checked_sub(self, rhs: Self) -> Result<Money, MoneyError> {
        if self.currency != rhs.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: rhs.currency,
            });
        }
        let amount = self.amount.checked_sub(rhs.amount)?;
        Ok(Money {
            amount,
            currency: self.currency,
        })
    }
}

impl From<PositiveMoney> for Money {
    fn from(value: PositiveMoney) -> Self {
        value.as_money()
    }
}

/// Fee rate expressed in basis points (1 bps = 0.01% = 1 / 10,000).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct BasisPoints(u32);

impl BasisPoints {
    /// Creates a [`BasisPoints`] value (`250` = `2.50%`).
    #[must_use]
    pub const fn new(bps: u32) -> Self {
        Self(bps)
    }

    /// Returns the raw basis-point integer.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<u32> for BasisPoints {
    fn from(value: u32) -> Self {
        Self(value)
    }
}

impl From<BasisPoints> for u32 {
    fn from(value: BasisPoints) -> Self {
        value.0
    }
}

impl fmt::Display for BasisPoints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bps", self.0)
    }
}

/// Calculates a deterministic fee using `i128` intermediate integer arithmetic:
/// `((gross * bps + 5_000) / 10_000) + fixed` (half-up rounding).
pub fn calculate_fee(
    gross: PositiveMinorUnits,
    bps: BasisPoints,
    fixed: NonNegativeMinorUnits,
) -> Result<NonNegativeMinorUnits, MoneyError> {
    let gross_i128 = i128::from(gross.get());
    let bps_i128 = i128::from(bps.get());
    let fixed_i128 = i128::from(fixed.get());

    let variable = gross_i128
        .checked_mul(bps_i128)
        .and_then(|v| v.checked_add(5_000))
        .ok_or(MoneyError::Overflow)?
        / 10_000;

    let total = variable
        .checked_add(fixed_i128)
        .ok_or(MoneyError::Overflow)?;
    let total_i64 = i64::try_from(total).map_err(|_| MoneyError::Overflow)?;
    NonNegativeMinorUnits::new(total_i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc01_currency_mismatch_and_overflow_safety() -> Result<(), Box<dyn std::error::Error>> {
        let usd = Money::new(NonNegativeMinorUnits::new(1000)?, Currency::USD);
        let eur = Money::new(NonNegativeMinorUnits::new(500)?, Currency::EUR);

        assert_eq!(
            usd.checked_add(eur),
            Err(MoneyError::CurrencyMismatch {
                left: Currency::USD,
                right: Currency::EUR,
            })
        );
        assert_eq!(
            usd.checked_sub(eur),
            Err(MoneyError::CurrencyMismatch {
                left: Currency::USD,
                right: Currency::EUR,
            })
        );

        let near_max = NonNegativeMinorUnits::new(i64::MAX - 5)?;
        let ten = NonNegativeMinorUnits::new(10)?;
        assert_eq!(near_max.checked_add(ten), Err(MoneyError::Overflow));

        let small = NonNegativeMinorUnits::new(50)?;
        let big = NonNegativeMinorUnits::new(51)?;
        assert_eq!(small.checked_sub(big), Err(MoneyError::Underflow));

        let pos_max = PositiveMinorUnits::new(i64::MAX)?;
        let pos_one = PositiveMinorUnits::new(1)?;
        assert_eq!(pos_max.checked_add(pos_one), Err(MoneyError::Overflow));

        Ok(())
    }

    #[test]
    fn tc02_basis_point_fee_accuracy_and_exponents() -> Result<(), Box<dyn std::error::Error>> {
        // $100.00 (10000) at 250 bps + 30 = 280
        let fee_100 = calculate_fee(
            PositiveMinorUnits::new(10_000)?,
            BasisPoints::new(250),
            NonNegativeMinorUnits::new(30)?,
        )?;
        assert_eq!(fee_100.get(), 280);

        // $1.00 (100) at 290 bps + 30 = 2.9 -> rounds half-up to 3 + 30 = 33
        let fee_1 = calculate_fee(
            PositiveMinorUnits::new(100)?,
            BasisPoints::new(290),
            NonNegativeMinorUnits::new(30)?,
        )?;
        assert_eq!(fee_1.get(), 33);

        // Exact half tie: 100 * 250 = 25000 -> 2.5 -> rounds half-up to 3
        let fee_half = calculate_fee(
            PositiveMinorUnits::new(100)?,
            BasisPoints::new(250),
            NonNegativeMinorUnits::ZERO,
        )?;
        assert_eq!(fee_half.get(), 3);

        // Just below half: 100 * 249 = 24900 -> 2.49 -> rounds to 2
        let fee_below = calculate_fee(
            PositiveMinorUnits::new(100)?,
            BasisPoints::new(249),
            NonNegativeMinorUnits::ZERO,
        )?;
        assert_eq!(fee_below.get(), 2);

        // Currency exponents
        assert_eq!(Currency::USD.minor_unit_exponent(), 2);
        assert_eq!(Currency::EUR.minor_unit_exponent(), 2);
        assert_eq!(Currency::GBP.minor_unit_exponent(), 2);
        assert_eq!(Currency::AED.minor_unit_exponent(), 2);
        assert_eq!(Currency::KWD.minor_unit_exponent(), 3);
        assert_eq!(Currency::JPY.minor_unit_exponent(), 0);

        // FromStr and as_str
        for ccy in [
            Currency::USD,
            Currency::EUR,
            Currency::GBP,
            Currency::AED,
            Currency::KWD,
            Currency::JPY,
        ] {
            let parsed: Currency = ccy.as_str().parse()?;
            assert_eq!(parsed, ccy);
        }
        assert!("BTC".parse::<Currency>().is_err());

        Ok(())
    }

    #[test]
    fn serde_rejects_invalid_minor_units() {
        assert!(serde_json::from_str::<PositiveMinorUnits>("0").is_err());
        assert!(serde_json::from_str::<PositiveMinorUnits>("-10").is_err());
        assert!(serde_json::from_str::<NonNegativeMinorUnits>("-1").is_err());
        assert!(serde_json::from_str::<NonNegativeMinorUnits>("0").is_ok());
        assert!(serde_json::from_str::<PositiveMinorUnits>("1").is_ok());
    }
}
