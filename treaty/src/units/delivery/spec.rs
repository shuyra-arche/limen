//! Borrowed, validated 0x8004 templates. No input word confers authority.
use super::{Error, Error::Invalid, Identity, RequestKey};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Limit {
    Operation {
        kind: u64,
        rights: u64,
        distribution: u64,
        scope: Scope,
    },
    Observation {
        kind: u64,
        condition: u64,
        distribution: u64,
        parameters: [u64; 4],
    },
    Role {
        namespace: u64,
        kind: u64,
        distribution: u64,
    },
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Scope {
    Instance,
    Range(u64, u64),
    Whole,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Target {
    Exact(Identity),
    Produced(u64),
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Template {
    pub target: Target,
    pub limit: Limit,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Spec<'a> {
    Grant { modes: u64, template: Template },
    Initial(Initial<'a>),
    Bytes(Identity, u64),
    Payload(Identity, u64),
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Initial<'a> {
    pub request: RequestKey,
    pub contract: u64,
    pub version: u64,
    pub operation: u64,
    pub allow_start_view: bool,
    pub count: u64,
    templates: &'a [u64],
}
impl Initial<'_> {
    pub fn templates(&self) -> impl Iterator<Item = Template> + '_ {
        let mut words = Reader(self.templates);
        (0..self.count).map(move |_| {
            words
                .template(Some(self.count))
                .expect("validated immutable input")
        })
    }
}
struct Reader<'a>(&'a [u64]);
impl Reader<'_> {
    fn word(&mut self) -> Result<u64, Error> {
        let (first, rest) = self.0.split_first().ok_or(Invalid)?;
        self.0 = rest;
        Ok(*first)
    }
    fn nonzero(&mut self) -> Result<u64, Error> {
        match self.word()? {
            0 => Err(Invalid),
            n => Ok(n),
        }
    }
    fn identity(&mut self) -> Result<Identity, Error> {
        super::identity([self.word()?, self.word()?])
    }
    fn template(&mut self, group: Option<u64>) -> Result<Template, Error> {
        let target = match self.word()? {
            1 => Target::Exact(self.identity()?),
            2 => {
                let index = self.word()?;
                if index >= group.ok_or(Invalid)? {
                    return Err(Invalid);
                }
                Target::Produced(index)
            }
            _ => return Err(Invalid),
        };
        Ok(Template {
            target,
            limit: self.limit()?,
        })
    }
    fn limit(&mut self) -> Result<Limit, Error> {
        let (tag, a, b, distribution) = (self.word()?, self.word()?, self.word()?, self.word()?);
        if distribution > 7 {
            return Err(Invalid);
        }
        match tag {
            1 => {
                let mask = match a {
                    1 | 5 | 6 => 7,
                    2 => 511,
                    3 => 8191,
                    4 => 15,
                    _ => return Err(Invalid),
                };
                if b == 0 || b & !mask != 0 {
                    return Err(Invalid);
                }
                let scope = match self.word()? {
                    0 => Scope::Instance,
                    1 if a <= 3 => {
                        let start = self.word()?;
                        let length = self.nonzero()?;
                        start.checked_add(length).ok_or(Invalid)?;
                        Scope::Range(start, length)
                    }
                    2 if a == 3 => Scope::Whole,
                    _ => return Err(Invalid),
                };
                Ok(Limit::Operation {
                    kind: a,
                    rights: b,
                    distribution,
                    scope,
                })
            }
            2 => {
                let mut parameters = [0; 4];
                match (a, b) {
                    (4, 1 | 3) | (5..=7, 1) => (),
                    (4, 2) => parameters[0] = self.nonzero()?,
                    (3, 1) => {
                        parameters[..2].copy_from_slice(&self.identity()?);
                        parameters[2] = self.word()?;
                        parameters[3] = self.word()?;
                        if !matches!(parameters[3], 1 | 2 | 4) {
                            return Err(Invalid);
                        }
                    }
                    _ => return Err(Invalid),
                }
                Ok(Limit::Observation {
                    kind: a,
                    condition: b,
                    distribution,
                    parameters,
                })
            }
            3 if matches!((a,b),(0,1..=4)|(0x1000,1..=5|7..=9|11)|
                (0x101|0x201|0x204,1..=5)|(0x104|0x301,1..=2)|
                (0x203|0x206|0x401|0x501|0x601,1)|(0x1005|0x100f,1..=3)|
                (0x1006|0x100b,32)|(0x100c,32..=33)|(0x100e,1..=8)) =>
            {
                Ok(Limit::Role {
                    namespace: a,
                    kind: b,
                    distribution,
                })
            }
            _ => Err(Invalid),
        }
    }
}
impl Limit {
    pub fn decode(words: &[u64]) -> Result<Self, Error> {
        let mut r = Reader(words);
        let limit = r.limit()?;
        if !r.0.is_empty() {
            return Err(Invalid);
        }
        Ok(limit)
    }
}
impl<'a> Spec<'a> {
    pub fn decode(words: &'a [u64]) -> Result<Self, Error> {
        let mut r = Reader(words);
        let spec = match r.word()? {
            1 => {
                let modes = r.nonzero()?;
                if modes > 7 {
                    return Err(Invalid);
                }
                Self::Grant {
                    modes,
                    template: r.template(None)?,
                }
            }
            2 => {
                let route = r.identity()?;
                let contract = r.nonzero()?;
                let version = r.word()?;
                let operation = r.nonzero()?;
                let sequence = r.nonzero()?;
                let flags = r.word()?;
                let count = r.nonzero()?;
                if !(1..=u16::MAX as u64).contains(&(version >> 16))
                    || flags > 1
                    || flags == 1 && (contract, operation) != (0x1001, 3)
                    || count > 32
                {
                    return Err(Invalid);
                }
                let templates = r.0;
                for _ in 0..count {
                    r.template(Some(count))?;
                }
                Self::Initial(Initial {
                    request: RequestKey { route, sequence },
                    contract,
                    version,
                    operation,
                    allow_start_view: flags != 0,
                    count,
                    templates,
                })
            }
            3 => Self::Bytes(r.identity()?, r.nonzero()?),
            4 => Self::Payload(r.identity()?, r.nonzero()?),
            _ => return Err(Invalid),
        };
        if !r.0.is_empty() {
            return Err(Invalid);
        }
        Ok(spec)
    }
}
