//! Одиниці для показу. Внутрішньо все метричне.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
    #[default]
    Metric,
    Imperial,
}

impl Units {
    pub fn length(&self, m: f64) -> String {
        match self {
            Units::Metric => format!("{m:.2} м"),
            Units::Imperial => {
                let total_in = m / 0.0254;
                let ft = (total_in / 12.0).floor();
                let inch = total_in - ft * 12.0;
                format!("{ft:.0} ft {inch:.0} in")
            }
        }
    }

    pub fn mass(&self, t: f64) -> String {
        match self {
            Units::Metric => format!("{t:.1} т"),
            Units::Imperial => format!("{:.0} lb", t * 2204.62),
        }
    }

    pub fn distance(&self, m: f64) -> String {
        match self {
            Units::Metric => format!("{:.1} км", m / 1000.0),
            Units::Imperial => format!("{:.1} mi", m / 1609.344),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        assert_eq!(Units::Metric.length(4.0), "4.00 м");
        assert_eq!(Units::Imperial.length(0.3048), "1 ft 0 in");
        assert_eq!(Units::Imperial.distance(1609.344), "1.0 mi");
    }
}
