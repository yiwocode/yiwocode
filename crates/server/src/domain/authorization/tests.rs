use super::*;
use crate::domain::login::Client;
use SessionAction::*;

const ALL: Capabilities = Capabilities {
    administer: true,
    view: true,
    execute: true,
    approve: true,
    git_write: true,
    share: true,
};
const PROJECT: ProjectId = ProjectId(1);
const SESSION: SessionId = SessionId(2);
const CURRENT: ProfileId = ProfileId(3);
const TARGET: ProfileId = ProfileId(4);
const PROFILES: [ProfileGrant; 2] = [
    ProfileGrant {
        id: CURRENT,
        visible: false,
        execute: true,
    },
    ProfileGrant {
        id: TARGET,
        visible: true,
        execute: true,
    },
];
const OWNER: SessionGrant = SessionGrant {
    id: SESSION,
    profile: CURRENT,
    scope: SessionScope::Owner { approve: true },
};
const MEMBER: ProjectGrant<'static> = ProjectGrant {
    id: PROJECT,
    execute: true,
    git_write: true,
    session: Some(OWNER),
    profiles: &PROFILES,
};

fn facts(project: ProjectGrant<'_>) -> Grants<'_> {
    Grants {
        server: "server",
        user: "user",
        login: DeviceLoginId([1; 16]),
        binding: Binding {
            client: Client::Cli,
            device: [2; 16],
        },
        device: ALL,
        service: ALL,
        project: Some(project),
    }
}

fn session(action: SessionAction) -> Request {
    Request::Session(PROJECT, SESSION, action)
}

#[test]
fn role_and_session_scope_bound_even_overly_broad_grants() {
    for (role, admin, writer) in [
        (Role::Admin, true, true),
        (Role::Member, false, true),
        (Role::Viewer, false, false),
    ] {
        for (scope, control, approve, share) in [
            (SessionScope::View, false, false, false),
            (SessionScope::Control { approve: false }, true, false, false),
            (SessionScope::Control { approve: true }, true, true, false),
            (SessionScope::Owner { approve: false }, true, false, true),
            (SessionScope::Owner { approve: true }, true, true, true),
        ] {
            let grants = facts(ProjectGrant {
                session: Some(SessionGrant { scope, ..OWNER }),
                ..MEMBER
            });
            let allows = |request| role.permits(request, &grants);
            assert_eq!(allows(Request::Administer), admin);
            assert!(allows(Request::ReadProject(PROJECT)));
            assert_eq!(allows(Request::WriteGit(PROJECT)), writer);
            assert_eq!(allows(Request::UseProfile(PROJECT, CURRENT)), writer);
            assert!(!allows(Request::ViewProfile(PROJECT, CURRENT)));
            assert!(allows(Request::ViewProfile(PROJECT, TARGET)));
            for action in [View, Subscribe, Replay, Download] {
                assert!(allows(session(action)));
            }
            for action in [
                Control,
                Enqueue,
                Claim,
                Dispatch,
                Handoff { target: TARGET },
            ] {
                assert_eq!(allows(session(action)), writer && control);
            }
            assert_eq!(allows(session(Approve)), writer && approve);
            assert_eq!(allows(session(Share)), writer && share);
        }
    }
}

#[test]
fn admin_cannot_infer_a_private_session_or_cross_a_project_boundary() {
    let grants = facts(MEMBER);
    let missing = Grants {
        project: None,
        ..grants
    };
    assert!(Role::Admin.permits(Request::Administer, &missing));
    for request in [
        Request::ReadProject(PROJECT),
        Request::WriteGit(PROJECT),
        Request::ViewProfile(PROJECT, TARGET),
        Request::UseProfile(PROJECT, CURRENT),
        session(View),
    ] {
        assert!(!Role::Admin.permits(request, &missing));
        assert!(!Role::Admin.permits(
            request,
            &facts(ProjectGrant {
                id: ProjectId(9),
                ..MEMBER
            })
        ));
    }
    for restricted in [
        missing,
        facts(ProjectGrant {
            session: None,
            ..MEMBER
        }),
        facts(ProjectGrant {
            session: Some(SessionGrant {
                id: SessionId(99),
                ..OWNER
            }),
            ..MEMBER
        }),
        Grants {
            device: Capabilities { view: false, ..ALL },
            ..grants
        },
        Grants {
            service: Capabilities { view: false, ..ALL },
            ..grants
        },
    ] {
        for action in [
            View,
            Subscribe,
            Replay,
            Download,
            Control,
            Enqueue,
            Claim,
            Dispatch,
            Approve,
            Share,
            Handoff { target: TARGET },
        ] {
            assert!(!Role::Admin.permits(session(action), &restricted));
        }
    }
}

#[test]
fn recheck_execution_including_the_actual_profile_at_every_stage() {
    let grants = facts(MEMBER);
    let blocked = [ProfileGrant {
        execute: false,
        ..PROFILES[0]
    }];
    let duplicate = [PROFILES[0], PROFILES[0]];
    for restricted in [
        facts(ProjectGrant {
            execute: false,
            ..MEMBER
        }),
        facts(ProjectGrant {
            profiles: &PROFILES[1..],
            ..MEMBER
        }),
        facts(ProjectGrant {
            profiles: &blocked,
            ..MEMBER
        }),
        facts(ProjectGrant {
            profiles: &duplicate,
            ..MEMBER
        }),
        Grants {
            device: Capabilities {
                execute: false,
                ..ALL
            },
            ..grants
        },
        Grants {
            service: Capabilities {
                execute: false,
                ..ALL
            },
            ..grants
        },
    ] {
        assert!(Role::Member.permits(session(Replay), &restricted));
        assert!(!Role::Member.permits(Request::UseProfile(PROJECT, CURRENT), &restricted));
        for action in [
            Control,
            Enqueue,
            Claim,
            Dispatch,
            Approve,
            Handoff { target: TARGET },
        ] {
            assert!(!Role::Member.permits(session(action), &restricted));
        }
    }
    let current_only = facts(ProjectGrant {
        profiles: &PROFILES[..1],
        ..MEMBER
    });
    assert!(Role::Member.permits(session(Control), &current_only));
    assert!(!Role::Member.permits(session(Handoff { target: TARGET }), &current_only));
}

#[test]
fn device_and_service_limits_are_independent_caps() {
    let grants = facts(MEMBER);
    for (request, limit) in [
        (
            session(Approve),
            Capabilities {
                approve: false,
                ..ALL
            },
        ),
        (
            session(Share),
            Capabilities {
                share: false,
                ..ALL
            },
        ),
        (
            Request::WriteGit(PROJECT),
            Capabilities {
                git_write: false,
                ..ALL
            },
        ),
        (
            Request::Administer,
            Capabilities {
                administer: false,
                ..ALL
            },
        ),
    ] {
        for restricted in [
            Grants {
                device: limit,
                ..grants
            },
            Grants {
                service: limit,
                ..grants
            },
        ] {
            assert!(!Role::Admin.permits(request, &restricted));
            assert!(Role::Admin.permits(session(Control), &restricted));
        }
    }
    assert!(!Role::Member.permits(
        Request::WriteGit(PROJECT),
        &facts(ProjectGrant {
            git_write: false,
            ..MEMBER
        })
    ));
}
