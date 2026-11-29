//! Game account ids of a master account. Every master account has a number (`account.master_no`, 1, 2, 3, …) and owns
//! a block of [`BLOCK`] consecutive game account ids that is the same in every realm:
//!
//! `id = base + BLOCK * (master_no - 1) + slot`, slot 0 to 2.
//!
//! So the game accounts of one person sit next to each other in the game database, and the master account of an id is
//! `(id - base) / BLOCK + 1` even without the web database.

/// Game accounts that fit in a block.
pub const BLOCK: u32 = 3;

/// The ids of a master account's block, `None` if they do not fit in the game's id range.
pub fn block(base: u32, master_no: i64) -> Option<[u32; BLOCK as usize]> {
    let n = u32::try_from(master_no.checked_sub(1)?).ok()?;
    let first = n.checked_mul(BLOCK)?.checked_add(base)?;
    let last = first.checked_add(BLOCK - 1)?;
    // rAthena's account ids are signed 32 bit numbers in several places
    (last <= i32::MAX as u32).then(|| std::array::from_fn(|i| first + i as u32))
}

/// The lowest id of the block that none of `used` (the account's game account ids in this realm) has.
pub fn next_free(base: u32, master_no: i64, used: &[i64]) -> Option<u32> {
    block(base, master_no)?
        .into_iter()
        .find(|id| !used.contains(&i64::from(*id)))
}

/// The master account number an id belongs to, `None` below the base.
pub fn master_of(base: u32, game_account_id: u32) -> Option<i64> {
    game_account_id
        .checked_sub(base)
        .map(|d| i64::from(d / BLOCK) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_next_to_each_other() {
        assert_eq!(block(2_000_000, 1), Some([2_000_000, 2_000_001, 2_000_002]));
        assert_eq!(block(2_000_000, 2), Some([2_000_003, 2_000_004, 2_000_005]));
        assert_eq!(block(2_000_000, 0), None);
        assert_eq!(block(2_000_000, i64::MAX), None);
    }

    #[test]
    fn the_lowest_free_slot_is_used() {
        assert_eq!(next_free(2_000_000, 2, &[]), Some(2_000_003));
        assert_eq!(next_free(2_000_000, 2, &[2_000_003]), Some(2_000_004));
        assert_eq!(next_free(2_000_000, 2, &[2_000_004]), Some(2_000_003));
        assert_eq!(
            next_free(2_000_000, 2, &[2_000_003, 2_000_004, 2_000_005]),
            None
        );
        // an old game account linked from elsewhere does not take a slot
        assert_eq!(next_free(2_000_000, 2, &[1_500_000]), Some(2_000_003));
    }

    #[test]
    fn an_id_leads_back_to_its_master_account() {
        assert_eq!(master_of(2_000_000, 2_000_000), Some(1));
        assert_eq!(master_of(2_000_000, 2_000_002), Some(1));
        assert_eq!(master_of(2_000_000, 2_000_003), Some(2));
        assert_eq!(master_of(2_000_000, 1), None);
    }
}
