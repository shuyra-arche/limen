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
            receipt.replay(authority.identity(), |done| {
                done.matches_split(source, &[cut], &outputs)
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
            receipt.replay(authority.identity(), |done| {
                done.matches_merge(&sources, output)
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
