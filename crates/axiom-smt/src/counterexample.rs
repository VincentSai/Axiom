//! Exact solver assignments and the legacy numeric JSON compatibility boundary.
use axiom_ast::{FunctionDecl, Module, Type, TypeDef};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    ops::Deref,
    sync::OnceLock,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum ModelValue {
    Int(String),
    DecimalMicros(String),
    Bool(bool),
    Real(String),
    Approximate(f64),
    Unavailable,
}

pub type Assignments = BTreeMap<String, ModelValue>;

#[derive(Default, Clone, Debug)]
pub struct CounterExample {
    values: Assignments,
    // Only materialized for callers using the old read-only HashMap interface.
    legacy: OnceLock<HashMap<String, f64>>,
}

impl PartialEq for CounterExample {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl CounterExample {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn assignments(&self) -> &Assignments {
        &self.values
    }
    pub fn exact_i64(&self, name: &str) -> Option<i64> {
        match self.values.get(name)? {
            ModelValue::Int(s) | ModelValue::DecimalMicros(s) => s.parse().ok(),
            _ => None,
        }
    }

    pub(crate) fn from_model(values: Assignments) -> Self {
        Self {
            values,
            legacy: OnceLock::new(),
        }
    }

    pub(crate) fn with_types(mut self, func: &FunctionDecl, module: Option<&Module>) -> Self {
        let mut inputs = Assignments::new();
        for p in &func.params {
            self.collect_input(&p.name, &p.ty, module, 0, &mut inputs);
        }
        Self::from_model(inputs)
    }

    fn collect_input(
        &mut self,
        name: &str,
        ty: &Type,
        module: Option<&Module>,
        depth: usize,
        inputs: &mut Assignments,
    ) {
        if let (Type::Custom(id), Some(m)) = (ty, module) {
            if depth < m.types.len() {
                if let Some(TypeDef::Record { fields, .. }) = m
                    .types
                    .iter()
                    .find(|t| matches!(t, TypeDef::Record { name, .. } if name == id))
                {
                    for f in fields {
                        self.collect_input(
                            &format!("{name}_{}", f.name),
                            &f.ty,
                            module,
                            depth + 1,
                            inputs,
                        );
                    }
                    return;
                }
            }
        }
        let value = match (ty, self.values.remove(name)) {
            (Type::Decimal, Some(ModelValue::Int(s))) => ModelValue::DecimalMicros(s),
            (_, Some(v)) => v,
            (_, None) => ModelValue::Unavailable,
        };
        inputs.insert(name.into(), value);
    }
}

impl fmt::Display for CounterExample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (name, v)) in self.values.iter().enumerate() {
            if i != 0 {
                write!(f, ", ")?;
            }
            write!(f, "{name} = ")?;
            match v {
                ModelValue::Int(s) => write!(f, "{s} (Int)")?,
                ModelValue::DecimalMicros(s) => write!(f, "{s} (DecimalMicros)")?,
                ModelValue::Real(s) => write!(f, "{s} (Real)")?,
                ModelValue::Bool(b) => write!(f, "{b} (Bool)")?,
                ModelValue::Approximate(n) => write!(f, "{n} (approximate)")?,
                ModelValue::Unavailable => write!(f, "<unavailable>")?,
            }
        }
        Ok(())
    }
}

impl From<HashMap<String, f64>> for CounterExample {
    fn from(map: HashMap<String, f64>) -> Self {
        Self::from_model(
            map.into_iter()
                .map(|(k, v)| (k, ModelValue::Approximate(v)))
                .collect(),
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Number {
    Integer(i64),
    Float(f64),
}

impl ModelValue {
    fn legacy_number(&self) -> Option<Number> {
        match self {
            Self::Int(s) | Self::DecimalMicros(s) => s.parse().ok().map(Number::Integer),
            Self::Approximate(n) => Some(Number::Float(*n)),
            Self::Real(s) => {
                let v = if let Some((a, b)) = s.split_once('/') {
                    a.parse::<f64>().ok()? / b.parse::<f64>().ok()?
                } else {
                    s.parse().ok()?
                };
                v.is_finite().then_some(Number::Float(v))
            }
            _ => None,
        }
    }
}

impl Number {
    fn approximate(self) -> f64 {
        match self {
            Self::Integer(i) => i as f64,
            Self::Float(v) => v,
        }
    }
}

impl Deref for CounterExample {
    type Target = HashMap<String, f64>;
    fn deref(&self) -> &Self::Target {
        self.legacy.get_or_init(|| {
            self.values
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.legacy_number()?.approximate())))
                .collect()
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Wire {
    counter_example: Option<BTreeMap<String, Number>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    counter_example_exact: Option<Assignments>,
}

impl Wire {
    fn from_model(model: Option<&CounterExample>) -> Self {
        Self {
            counter_example: model.map(|ce| {
                ce.values
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.legacy_number()?)))
                    .collect()
            }),
            counter_example_exact: model.map(|ce| ce.values.clone()),
        }
    }
    fn into_model(self) -> Option<CounterExample> {
        self.counter_example_exact
            .map(CounterExample::from_model)
            .or_else(|| {
                self.counter_example.map(|numbers| {
                    CounterExample::from_model(
                        numbers
                            .into_iter()
                            .map(|(k, n)| (k, ModelValue::Approximate(n.approximate())))
                            .collect(),
                    )
                })
            })
    }
}

impl Serialize for CounterExample {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Wire::from_model(Some(self)).serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for CounterExample {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Wire::deserialize(d)?.into_model().unwrap_or_default())
    }
}

pub mod optional {
    use super::*;
    pub fn serialize<S: Serializer>(
        ce: &Option<CounterExample>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Wire::from_model(ce.as_ref()).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<CounterExample>, D::Error> {
        Ok(Wire::deserialize(d)?.into_model())
    }
}
