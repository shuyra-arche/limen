//! Compare the public construction paths with the source and subject rules
//! independently, including exact-generation and cross-scope collisions.
use super::*;
use crate::basis::{nest::NestId, unit::room_units};
use crate::utils::identity::treaty::{Key, Slot};
use std::{boxed::Box, vec::Vec};

#[derive(Clone, Copy)]
enum Sources {
    Any,
    Pier(PierId),
    Exact(LinkId),
    List(&'static [LinkId]),
}

#[derive(Clone, Copy)]
enum Subjects {
    Any,
    Admitted,
    Listed(&'static [UnitId]),
}

#[derive(Clone, Copy)]
struct Scope {
    deck: DeckId,
    qualification: QualificationId,
    sources: Sources,
    subjects: Subjects,
}

impl Scope {
    fn permits(self, child: Self) -> bool {
        use Sources::{Exact, List, Pier};
        let source = match (self.sources, child.sources) {
            (Sources::Any, _) => true,
            (Pier(a), Pier(b)) => a == b,
            (Pier(a), Exact(b)) => a == b.source(),
            (Pier(a), List(b)) => b.iter().all(|link| link.source() == a),
            (Exact(a), Exact(b)) => a == b,
            (List(a), Exact(b)) => a.contains(&b),
            (List(a), List(b)) => b.iter().all(|link| a.contains(link)),
            _ => false,
        };
        let subject = match (self.subjects, child.subjects) {
            (Subjects::Any, _) => true,
            (Subjects::Admitted, Subjects::Admitted | Subjects::Listed(_)) => true,
            (Subjects::Listed(a), Subjects::Listed(b)) => b.iter().all(|unit| a.contains(unit)),
            _ => false,
        };
        self.deck == child.deck && self.qualification == child.qualification && source && subject
    }
}

fn list<T: Copy, const N: usize>(items: [T; N]) -> &'static [T] {
    Box::leak(Box::new(items))
}

#[test]
fn all_scope_pairs_preserve_both_selections_and_the_original_coverage_rule() {
    let (_pool, [first, second, other]) = room_units::<3>();
    let units: [&'static [UnitId]; 6] = [
        &[],
        list([first]),
        list([second]),
        list([first, second]),
        list([second, first, first]),
        list([second; 8]),
    ];
    let one = Generation::FIRST;
    let two = Generation::next(Some(one)).unwrap();
    let nest = NestId {
        scope: 17,
        generation: one,
    };
    let at = |owner, generation| DeckId::at(owner, Key::new((), Slot::new(2).unwrap(), generation));
    let decks = [
        at(nest, one),
        at(nest, two),
        at(NestId { scope: 19, ..nest }, one),
        at(
            NestId {
                generation: two,
                ..nest
            },
            one,
        ),
    ];
    let mut cases = Vec::new();
    for deck in decks {
        for id in [13, 17] {
            let qualification = QualificationId(NonZeroUsize::new(id).unwrap());
            let base = Scope {
                deck,
                qualification,
                sources: Sources::Any,
                subjects: Subjects::Any,
            };
            let rights = Rights::READ;
            cases.push((
                base,
                UseRequest::for_qualified_piers(deck, qualification, rights)
                    .audience
                    .unwrap(),
            ));
            cases.push((
                Scope {
                    subjects: Subjects::Admitted,
                    ..base
                },
                UseRequest::for_admitted(deck, qualification, rights)
                    .audience
                    .unwrap(),
            ));
            for members in units {
                let audience = UseRequest::for_units(deck, qualification, members, rights)
                    .unwrap()
                    .audience
                    .unwrap();
                assert_eq!(audience.selected_units(deck, qualification), Some(members));
                for unit in [first, second, other] {
                    assert_eq!(
                        audience.allows_unit(deck, qualification, unit),
                        members.contains(&unit)
                    );
                }
                cases.push((
                    Scope {
                        subjects: Subjects::Listed(members),
                        ..base
                    },
                    audience,
                ));
            }
            assert_eq!(
                UseRequest::for_units(deck, qualification, list([first; 9]), rights),
                Err(Error::Capacity)
            );
            let [a, b] = [2, 3].map(|slot| PierId {
                qualification,
                slot: NonZeroUsize::new(slot).unwrap(),
            });
            for source in [a, b] {
                let audience = UseRequest::for_pier(deck, source, rights).audience.unwrap();
                assert_eq!(audience.pier(deck), Some(source));
                assert!(!audience.allows_unit(deck, qualification, first));
                cases.push((
                    Scope {
                        sources: Sources::Pier(source),
                        ..base
                    },
                    audience,
                ));
            }
            let link = |source, generation| LinkId {
                deck,
                source,
                generation,
            };
            let [a1, a2, b1, b2] = [link(a, one), link(a, two), link(b, one), link(b, two)];
            for original in [a1, a2, b1, b2] {
                let audience = Audience::reserved_source(original);
                assert_eq!(audience.pier(deck), Some(original.source()));
                cases.push((
                    Scope {
                        sources: Sources::Exact(original),
                        ..base
                    },
                    audience,
                ));
            }
            for paths in [
                list([a1]),
                list([a2]),
                list([a1, a2]),
                list([b1, a1]),
                list([a1, b1, a1]),
                list([b2; 8]),
            ] {
                let audience = UseRequest::for_reservations(deck, qualification, paths, rights)
                    .unwrap()
                    .audience
                    .unwrap();
                assert_eq!(audience.pier(deck), None);
                cases.push((
                    Scope {
                        sources: Sources::List(paths),
                        ..base
                    },
                    audience,
                ));
            }
            let foreign = link(
                PierId {
                    qualification: QualificationId(NonZeroUsize::new(91).unwrap()),
                    ..a
                },
                one,
            );
            let peer = LinkId {
                deck: *decks.iter().find(|other| **other != deck).unwrap(),
                ..a1
            };
            for invalid in [
                list([]),
                list([a1; 9]),
                list([a1, foreign]),
                list([a1, peer]),
            ] {
                assert_eq!(
                    UseRequest::for_reservations(deck, qualification, invalid, rights),
                    Err(Error::Scope)
                );
            }
        }
    }
    assert_eq!(cases.len(), 160);
    for &(scope, allowed) in &cases {
        assert_eq!(
            allowed.is_source_selection(),
            matches!(scope.subjects, Subjects::Any) && !matches!(scope.sources, Sources::List(_))
        );
        for &(child, target) in &cases {
            let expected = scope.permits(child);
            assert_eq!(
                allowed.covers(target),
                expected,
                "{allowed:?} -> {target:?}"
            );
            assert_eq!(
                allowed.pair(target).map(Audience::members),
                expected.then_some([allowed, target])
            );
        }
    }
}
