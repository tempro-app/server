use uuid::Uuid;

use super::*;

#[test]
fn an_email_is_the_same_member_in_any_case() {
    let email = MemberEmail::new("  Ana.Ruiz@Example.COM ").expect("email");
    assert_eq!(email.as_str(), "ana.ruiz@example.com");
    assert_eq!(email.address().as_str(), "ana.ruiz@example.com");
    assert_eq!(Ok(email), MemberEmail::new("ana.ruiz@example.com"));
    assert_eq!(MemberEmail::new("ana"), Err(CustomerError::InvalidEmail));
}

#[test]
fn debug_output_never_shows_the_email() {
    let email = MemberEmail::new("ana@example.com").expect("email");
    assert!(!format!("{email:?}").contains("ana"));
}

/// Every role against every permission.
#[test]
fn each_role_has_exactly_these_permissions() {
    use Permission::{ManageBusiness, NameAdmins, OfferOwnership, OwnAgenda};
    for (role, expected) in [
        (Role::Owner, [true; 4]),
        (Role::Admin, [true, true, false, false]),
        (Role::Professional, [true, false, false, false]),
    ] {
        let all = [OwnAgenda, ManageBusiness, NameAdmins, OfferOwnership];
        let allowed = all.map(|p| role.allows(p));
        assert_eq!(allowed, expected, "{role:?}");
    }
}

#[test]
fn a_role_round_trips_its_name() {
    for (role, name) in [
        (Role::Owner, "owner"),
        (Role::Admin, "admin"),
        (Role::Professional, "professional"),
    ] {
        assert_eq!(role.as_str(), name);
        assert_eq!(Role::parse(name), Ok(role));
    }
    for name in ["", "Owner", "root"] {
        assert_eq!(Role::parse(name), Err(UnknownRole), "{name}");
    }
}

#[test]
fn a_professional_only_uses_the_own_agenda() {
    let [own, other] = [1, 2].map(|n| StaffId::new(Uuid::from_u128(n)));
    let member = |role, staff| Membership {
        tenant: TenantId::new(Uuid::from_u128(3)),
        member: UserId::new(Uuid::from_u128(4)),
        role,
        staff,
        slug: Slug::new("salon").expect("slug"),
        business: DisplayName::new("Salon").expect("name"),
    };
    let professional = member(Role::Professional, Some(own));
    assert!(professional.may_use_agenda_of(own));
    assert!(!professional.may_use_agenda_of(other));
    assert!(!member(Role::Professional, None).may_use_agenda_of(own));
    for role in [Role::Owner, Role::Admin] {
        assert!(member(role, None).may_use_agenda_of(other), "{role:?}");
    }
}
