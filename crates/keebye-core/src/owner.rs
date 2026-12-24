//! Whose work something is, and whether it may still go on.
//!
//! Between a yes and the moment something is started or typed, the person can
//! sign out, switch accounts or lose Pro. So the account that said yes is kept
//! with the work and compared again right before every step.

/// Who is signed in. Not `Debug`: it names a person.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    person: String,
    /// Counts the logins. A refresh stays within its login. `None` while a new
    /// login is under way.
    login: Option<u64>,
}

/// What the account of this moment means for work somebody started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Go,
    /// The same account, which may not work with agents right now. Its login
    /// may need a refresh, or Pro has ended.
    Hold,
    /// Nobody is signed in.
    Away,
    /// Somebody else is signed in.
    Other,
}

impl Account {
    pub fn new(person: String, login: Option<u64>) -> Self {
        Self { person, login }
    }

    pub fn person(&self) -> &str {
        &self.person
    }

    /// The name of a person can change within a login, once the server has told
    /// more about them.
    pub fn is(&self, other: &Self) -> bool {
        self.person == other.person || self.login.is_some() && self.login == other.login
    }

    /// `may_work` says whether the account of this moment may work with agents.
    pub fn standing(&self, now: Option<&Self>, may_work: bool) -> Standing {
        match now {
            None => Standing::Away,
            Some(now) if !self.is(now) => Standing::Other,
            Some(_) if !may_work => Standing::Hold,
            Some(_) => Standing::Go,
        }
    }
}

/// Whether the words of `owner` can be shown to who is signed in now. Words
/// written while nobody was signed in belong to whoever uses the computer.
pub fn may_read(owner: Option<&Account>, now: Option<&Account>) -> bool {
    owner.is_none_or(|owner| now.is_some_and(|now| owner.is(now)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(person: &str, login: Option<u64>) -> Account {
        Account::new(person.into(), login)
    }

    #[test]
    fn a_refresh_is_not_a_new_person() {
        let ana = account("ana@example.com", Some(3));
        assert_eq!(ana.standing(Some(&ana), true), Standing::Go);
        // The server has told their ID meanwhile.
        let known = account("user_1", Some(3));
        assert_eq!(ana.standing(Some(&known), true), Standing::Go);
        assert_eq!(known.standing(Some(&ana), true), Standing::Go);
        // Signed in again as the same person.
        let again = account("ana@example.com", Some(5));
        assert_eq!(ana.standing(Some(&again), true), Standing::Go);
    }

    #[test]
    fn work_waits_for_its_own_account_and_never_goes_to_another() {
        let ana = account("ana@example.com", Some(3));
        let ben = account("ben@example.com", Some(5));
        for may_work in [true, false] {
            assert_eq!(ana.standing(None, may_work), Standing::Away);
            assert_eq!(ana.standing(Some(&ben), may_work), Standing::Other);
        }
        assert_eq!(ana.standing(Some(&ana), false), Standing::Hold);
        // Two logins under way are not the same login.
        let nobody_yet = account("ana@example.com", None);
        let other = account("ben@example.com", None);
        assert_eq!(nobody_yet.standing(Some(&other), true), Standing::Other);
        assert_eq!(ana.standing(Some(&nobody_yet), false), Standing::Hold);
    }

    #[test]
    fn words_are_shown_to_the_person_who_wrote_them() {
        let ana = account("ana@example.com", Some(3));
        let ben = account("ben@example.com", Some(5));
        assert!(may_read(Some(&ana), Some(&ana)));
        assert!(!may_read(Some(&ana), Some(&ben)));
        assert!(!may_read(Some(&ana), None));
        assert!(may_read(None, None));
        assert!(may_read(None, Some(&ben)));
    }
}
