//! Правила юрисдикцій як файли даних.
//!
//! Кожна країна (або регіон) описується JSON-файлом: допустимі габарити й маси,
//! перелік дозволів і погоджень з умовами, коли вони потрібні, джерела.
//! **Усі правила — чернетки для перевірки**, а не юридична консультація.
//! Вбудовані файли: Україна (`UA`), Польща (`PL`), загальний шаблон (`GENERIC`).

pub mod assess;
pub mod condition;
pub mod facts;
pub mod jurisdiction;

pub use assess::{assess, Assessment, Exceedance, TriggeredRequirement};
pub use condition::Condition;
pub use facts::{Facts, RouteFacts};
pub use jurisdiction::{Jurisdiction, Limits, RequirementKind, RequirementRule, Source};
