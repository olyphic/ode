// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! Code for displaying state events.

use matrix_sdk::ruma::events::room::member::MembershipChange;
use matrix_sdk::ruma::events::{AnyStateEventContentChange, StateEventContentChange};

use crate::prelude::*;

pub fn body_cow_state(ev: &AnySyncStateEvent) -> Cow<'static, str> {
    let event = match ev.content_change() {
        AnyStateEventContentChange::PolicyRuleRoom(StateEventContentChange::Original {
            content,
            ..
        }) => {
            let mut m = format!(
                "* updated the room policy rule for {:?} to {:?}",
                content.0.entity,
                content.0.recommendation.as_str()
            );

            if !content.0.reason.is_empty() {
                m.push_str(" (reason: ");
                m.push_str(&content.0.reason);
                m.push(')');
            }

            m
        },
        AnyStateEventContentChange::PolicyRuleServer(StateEventContentChange::Original {
            content,
            ..
        }) => {
            let mut m = format!(
                "* updated the server policy rule for {:?} to {:?}",
                content.0.entity,
                content.0.recommendation.as_str()
            );

            if !content.0.reason.is_empty() {
                m.push_str(" (reason: ");
                m.push_str(&content.0.reason);
                m.push(')');
            }

            m
        },
        AnyStateEventContentChange::PolicyRuleUser(StateEventContentChange::Original {
            content,
            ..
        }) => {
            let mut m = format!(
                "* updated the user policy rule for {:?} to {:?}",
                content.0.entity,
                content.0.recommendation.as_str()
            );

            if !content.0.reason.is_empty() {
                m.push_str(" (reason: ");
                m.push_str(&content.0.reason);
                m.push(')');
            }

            m
        },
        AnyStateEventContentChange::RoomAvatar(StateEventContentChange::Original {
            content,
            prev_content,
        }) => {
            let prev_url = prev_content.as_ref().and_then(|p| p.url.as_ref());

            match (prev_url, content.url) {
                (None, Some(_)) => return Cow::Borrowed("* added a room avatar"),
                (Some(old), Some(new)) => {
                    if old != &new {
                        return Cow::Borrowed("* replaced the room avatar");
                    }

                    return Cow::Borrowed("* updated the room avatar state");
                },
                (Some(_), None) => return Cow::Borrowed("* removed the room avatar"),
                (None, None) => return Cow::Borrowed("* updated the room avatar state"),
            }
        },
        AnyStateEventContentChange::RoomCanonicalAlias(StateEventContentChange::Original {
            content,
            prev_content,
        }) => {
            let old_canon = prev_content.as_ref().and_then(|p| p.alias.as_ref());
            let new_canon = content.alias.as_ref();

            match (old_canon, new_canon) {
                (None, Some(canon)) => {
                    format!("* updated the canonical alias for the room to: {canon}")
                },
                (Some(old), Some(new)) => {
                    if old != new {
                        format!("* updated the canonical alias for the room to: {new}")
                    } else {
                        return Cow::Borrowed("* removed the canonical alias for the room");
                    }
                },
                (Some(_), None) => {
                    return Cow::Borrowed("* removed the canonical alias for the room");
                },
                (None, None) => {
                    return Cow::Borrowed("* did not change the canonical alias");
                },
            }
        },
        AnyStateEventContentChange::RoomCreate(StateEventContentChange::Original {
            content,
            ..
        }) => {
            if content.federate {
                return Cow::Borrowed("* created a federated room");
            } else {
                return Cow::Borrowed("* created a non-federated room");
            }
        },
        AnyStateEventContentChange::RoomEncryption(StateEventContentChange::Original {
            ..
        }) => {
            return Cow::Borrowed("* updated the encryption settings for the room");
        },
        AnyStateEventContentChange::RoomGuestAccess(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!("* set guest access for the room to {:?}", content.guest_access.as_str())
        },
        AnyStateEventContentChange::RoomHistoryVisibility(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!(
                "* updated history visibility for the room to {:?}",
                content.history_visibility.as_str()
            )
        },
        AnyStateEventContentChange::RoomJoinRules(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!("* update the join rules for the room to {:?}", content.join_rule.as_str())
        },
        AnyStateEventContentChange::RoomMember(StateEventContentChange::Original {
            content,
            prev_content,
        }) => {
            let Ok(state_key) = UserId::parse(ev.state_key()) else {
                return Cow::Owned(format!(
                    "* failed to calculate membership change for {:?}",
                    ev.state_key()
                ));
            };

            let prev_details = prev_content.as_ref().map(|p| p.details());
            let change = content.membership_change(prev_details, ev.sender(), &state_key);

            match change {
                MembershipChange::None => {
                    format!("* did nothing to {state_key}")
                },
                MembershipChange::Error => {
                    format!("* failed to calculate membership change to {state_key}")
                },
                MembershipChange::Joined => {
                    return Cow::Borrowed("* joined the room");
                },
                MembershipChange::Left => {
                    return Cow::Borrowed("* left the room");
                },
                MembershipChange::Banned => {
                    format!("* banned {state_key} from the room")
                },
                MembershipChange::Unbanned => {
                    format!("* unbanned {state_key} from the room")
                },
                MembershipChange::Kicked => {
                    format!("* kicked {state_key} from the room")
                },
                MembershipChange::Invited => {
                    format!("* invited {state_key} to the room")
                },
                MembershipChange::KickedAndBanned => {
                    format!("* kicked and banned {state_key} from the room")
                },
                MembershipChange::InvitationAccepted => {
                    return Cow::Borrowed("* accepted an invitation to join the room");
                },
                MembershipChange::InvitationRejected => {
                    return Cow::Borrowed("* rejected an invitation to join the room");
                },
                MembershipChange::InvitationRevoked => {
                    format!("* revoked an invitation for {state_key} to join the room")
                },
                MembershipChange::Knocked => {
                    return Cow::Borrowed("* would like to join the room");
                },
                MembershipChange::KnockAccepted => {
                    format!("* accepted the room knock from {state_key}")
                },
                MembershipChange::KnockRetracted => {
                    return Cow::Borrowed("* retracted their room knock");
                },
                MembershipChange::KnockDenied => {
                    format!("* rejected the room knock from {state_key}")
                },
                MembershipChange::ProfileChanged { displayname_change, avatar_url_change } => {
                    match (displayname_change, avatar_url_change) {
                        (Some(change), avatar_change) => {
                            let mut m = match (change.old, change.new) {
                                (None, Some(new)) => {
                                    format!("* set their display name to {new:?}")
                                },
                                (Some(old), Some(new)) => {
                                    format!("* changed their display name from {old} to {new}")
                                },
                                (Some(_), None) => "* unset their display name".to_string(),
                                (None, None) => {
                                    "* made an unknown change to their display name".to_string()
                                },
                            };

                            if avatar_change.is_some() {
                                m.push_str(" and changed their user avatar");
                            }

                            m
                        },
                        (None, Some(change)) => {
                            match (change.old, change.new) {
                                (None, Some(_)) => {
                                    return Cow::Borrowed("* added a user avatar");
                                },
                                (Some(_), Some(_)) => {
                                    return Cow::Borrowed("* changed their user avatar");
                                },
                                (Some(_), None) => {
                                    return Cow::Borrowed("* removed their user avatar");
                                },
                                (None, None) => {
                                    return Cow::Borrowed(
                                        "* made an unknown change to their user avatar",
                                    );
                                },
                            }
                        },
                        (None, None) => {
                            return Cow::Borrowed("* changed their user profile");
                        },
                    }
                },
                ev => {
                    format!("* made an unknown membership change to {state_key}: {ev:?}")
                },
            }
        },
        AnyStateEventContentChange::RoomName(StateEventContentChange::Original {
            content, ..
        }) => {
            format!("* updated the room name to {:?}", content.name)
        },
        AnyStateEventContentChange::RoomPinnedEvents(StateEventContentChange::Original {
            ..
        }) => {
            return Cow::Borrowed("* updated the pinned events for the room");
        },
        AnyStateEventContentChange::RoomPolicy(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!("* updated the room policy server to {}", content.via)
        },
        AnyStateEventContentChange::RoomPowerLevels(StateEventContentChange::Original {
            ..
        }) => {
            return Cow::Borrowed("* updated the power levels for the room");
        },
        AnyStateEventContentChange::RoomServerAcl(StateEventContentChange::Original { .. }) => {
            return Cow::Borrowed("* updated the room's server ACLs");
        },
        AnyStateEventContentChange::RoomThirdPartyInvite(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!("* sent a third-party invite to {:?}", content.display_name)
        },
        AnyStateEventContentChange::RoomTombstone(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!(
                "* upgraded the room; replacement room is {}",
                content.replacement_room.as_str()
            )
        },
        AnyStateEventContentChange::RoomTopic(StateEventContentChange::Original {
            content,
            ..
        }) => {
            format!("* set the room topic to {:?}", content.topic)
        },
        AnyStateEventContentChange::SpaceChild(StateEventContentChange::Original { .. }) => {
            format!("* added a space child: {}", ev.state_key())
        },
        AnyStateEventContentChange::SpaceParent(StateEventContentChange::Original {
            content,
            ..
        }) => {
            if content.canonical {
                format!("* added a canonical parent space: {}", ev.state_key())
            } else {
                format!("* added a parent space: {}", ev.state_key())
            }
        },
        AnyStateEventContentChange::BeaconInfo(StateEventContentChange::Original { .. }) => {
            return Cow::Borrowed("* shared beacon information");
        },
        AnyStateEventContentChange::CallMember(StateEventContentChange::Original { .. }) => {
            return Cow::Borrowed("* updated membership for room call");
        },
        AnyStateEventContentChange::MemberHints(StateEventContentChange::Original {
            content,
            ..
        }) => {
            let mut m = String::from("* updated the list of service members in the room hints: ");

            for (i, member) in content.service_members.iter().enumerate() {
                if i != 0 {
                    m.push_str(", ");
                }

                m.push_str(member.as_str());
            }

            m
        },

        // Redacted variants of state events:
        AnyStateEventContentChange::PolicyRuleRoom(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated a room policy rule (redacted)");
        },
        AnyStateEventContentChange::PolicyRuleServer(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated a server policy rule (redacted)");
        },
        AnyStateEventContentChange::PolicyRuleUser(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated a user policy rule (redacted)");
        },
        AnyStateEventContentChange::RoomAvatar(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room avatar (redacted)");
        },
        AnyStateEventContentChange::RoomCanonicalAlias(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the canonical alias for the room (redacted)");
        },
        AnyStateEventContentChange::RoomCreate(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* created the room (redacted)");
        },
        AnyStateEventContentChange::RoomEncryption(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the encryption settings for the room (redacted)");
        },
        AnyStateEventContentChange::RoomGuestAccess(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed(
                "* updated the guest access configuration for the room (redacted)",
            );
        },
        AnyStateEventContentChange::RoomHistoryVisibility(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated history visilibity for the room (redacted)");
        },
        AnyStateEventContentChange::RoomJoinRules(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the join rules for the room (redacted)");
        },
        AnyStateEventContentChange::RoomMember(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room membership (redacted)");
        },
        AnyStateEventContentChange::RoomName(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room name (redacted)");
        },
        AnyStateEventContentChange::RoomPinnedEvents(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the pinned events for the room (redacted)");
        },
        AnyStateEventContentChange::RoomPolicy(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room policy server (redacted)");
        },
        AnyStateEventContentChange::RoomPowerLevels(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the power levels for the room (redacted)");
        },
        AnyStateEventContentChange::RoomServerAcl(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room's server ACLs (redacted)");
        },
        AnyStateEventContentChange::RoomThirdPartyInvite(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* sent a third-party invite (redacted)");
        },
        AnyStateEventContentChange::RoomTombstone(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* upgraded the room (redacted)");
        },
        AnyStateEventContentChange::RoomTopic(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* updated the room topic (redacted)");
        },
        AnyStateEventContentChange::SpaceChild(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* added a space child (redacted)");
        },
        AnyStateEventContentChange::SpaceParent(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* added a parent space (redacted)");
        },
        AnyStateEventContentChange::BeaconInfo(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("* shared beacon information (redacted)");
        },
        AnyStateEventContentChange::CallMember(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("Call membership changed");
        },
        AnyStateEventContentChange::MemberHints(StateEventContentChange::Redacted(_)) => {
            return Cow::Borrowed("Member hints changed");
        },

        // Handle unknown events:
        e => {
            format!("* sent an unknown state event: {:?}", e.event_type())
        },
    };

    return Cow::Owned(event);
}
