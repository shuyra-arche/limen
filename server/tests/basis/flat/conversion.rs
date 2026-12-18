use core::cell::Cell;

use super::{
    CellStorage, ConversionReceipt, ConversionSource, Error, Flat, FlatConversion, FlatPermit,
    HoldingAccess, PageOffset, TurnMode, replay_attempt,
};

pub(crate) fn interleave_split(
    flat: &Flat,
    source: ConversionSource,
    cut: PageOffset,
    outputs: [&'static CellStorage; 2],
    authority: HoldingAccess<FlatPermit>,
    receipt: &'static FlatConversion,
    mode: TurnMode,
) -> Result<ConversionReceipt, Error> {
    replay_attempt(
        || {
            receipt.replay(authority.identity(), |id, done| {
                done.matches_split(id, source, &[cut], &outputs)
            })
        },
        || {
            flat.split(source, cut, outputs, authority, receipt, mode)?;
            flat.prepare_slot(source.held)?;
            unreachable!("the original split input has been removed")
        },
    )
}

pub(crate) fn interleave_merge(
    flat: &Flat,
    sources: [ConversionSource; 2],
    output: &'static CellStorage,
    authority: HoldingAccess<FlatPermit>,
    receipt: &'static FlatConversion,
    mode: TurnMode,
) -> Result<ConversionReceipt, Error> {
    replay_attempt(
        || {
            receipt.replay(authority.identity(), |id, done| {
                done.matches_merge(id, &sources, output)
            })
        },
        || {
            flat.merge(sources, output, authority, receipt, mode)?;
            assert!(matches!(
                flat.prepare_slot(sources[1].held),
                Err(Error::Gone)
            ));
            flat.prepare_slot(sources[0].held)?;
            unreachable!("the original merge inputs have been removed")
        },
    )
}

#[test]
fn replays_only_the_original_result_published_before_failed_discovery() {
    let receipt = Cell::new(None);
    let original = 17;
    let result = 91;
    let replay = || match receipt.get() {
        Some((identity, outcome)) if identity == original => Ok(Some(outcome)),
        Some(_) => Err(Error::Conflict),
        None => Ok(None),
    };
    // Force the winning conversion to publish after the first replay and
    // remove the input before the losing invocation attempts discovery.
    assert_eq!(
        replay_attempt(replay, || {
            receipt.set(Some((original, result)));
            Err(Error::Gone)
        }),
        Ok(result)
    );
    receipt.take();
    assert_eq!(
        replay_attempt(replay, || Err(Error::Gone)),
        Err(Error::Gone)
    );
    assert_eq!(
        replay_attempt(replay, || {
            receipt.set(Some((original + 1, result)));
            Err(Error::Gone)
        }),
        Err(Error::Gone)
    );
    assert_eq!(
        replay_attempt(replay, || unreachable!()),
        Err(Error::Conflict)
    );
}

#[test]
fn history_rebuilds_both_scopes_without_a_live_slot_or_cell() {
    use crate::basis::flat::{FlatId, data::tests::boundaries};
    use crate::utils::{identity::treaty::Generation, sync::local};
    std::thread::spawn(|| {
        local::supply::<12>();
        // Real retired Ordinary identities exercise the replay projection in
        // isolation. A shared Cell itself is never admitted for conversion.
        let (_, _, source) = boundaries();
        let (_, _, peer) = boundaries();
        let flat = source.held.flat();
        let foreign = peer.held.flat();
        assert_ne!(flat, foreign);
        assert_eq!(source.held.local(), peer.held.local());
        let left = source.after.unwrap();
        let right = peer.after.unwrap();
        assert_ne!(left.cell(), right.cell());
        assert_eq!(source.round.position(left), peer.round.position(right));
        let saved = source.history();
        assert!(saved.matches(flat, &source));
        assert!(!saved.matches(foreign, &source));
        let reused = FlatId::at(
            flat.storage(),
            Generation::next(Some(flat.generation())).unwrap(),
        );
        assert!(!saved.matches(reused, &source));
        for other in [
            ConversionSource {
                held: peer.held,
                ..source
            },
            ConversionSource {
                round: peer.round,
                ..source
            },
            ConversionSource {
                after: peer.after,
                ..source
            },
            ConversionSource {
                after: None,
                ..source
            },
            ConversionSource {
                request: peer.request,
                ..source
            },
            ConversionSource {
                control: peer.control,
                ..source
            },
        ] {
            assert!(!saved.matches(flat, &other));
        }
        assert!(saved.matches(flat, &source));
    })
    .join()
    .unwrap();
}
