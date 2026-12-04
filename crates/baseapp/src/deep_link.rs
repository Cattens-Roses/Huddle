use matrix_sdk::ruma::{
    MatrixToUri, MatrixUri, OwnedRoomOrAliasId, OwnedServerName, OwnedUserId, matrix_uri::MatrixId,
};

#[derive(Clone, Debug)]
pub enum Target {
    Room {
        address: OwnedRoomOrAliasId,
        via: Vec<OwnedServerName>,
    },
    User(OwnedUserId),
}
pub fn parse(value: &str) -> Result<Target, String> {
    let value = value.trim();
    let (id, via) = if value.starts_with("matrix:") {
        let uri = MatrixUri::parse(value).map_err(|_| "Invalid Matrix link.")?;
        if uri
            .action()
            .is_some_and(|action| !matches!(action.as_str(), "join" | "chat"))
        {
            return Err("Unsupported Matrix link action.".into());
        }
        (uri.id().clone(), uri.via().to_vec())
    } else {
        let uri = MatrixToUri::parse(value).map_err(|_| "Invalid Matrix link.")?;
        (uri.id().clone(), uri.via().to_vec())
    };
    match id {
        MatrixId::Room(id) => Ok(Target::Room {
            address: id.into(),
            via,
        }),
        MatrixId::RoomAlias(id) => Ok(Target::Room {
            address: id.into(),
            via,
        }),
        MatrixId::Event(address, _) => Ok(Target::Room { address, via }),
        MatrixId::User(id) => Ok(Target::User(id)),
        _ => Err("Unsupported Matrix link.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn room_links_preserve_federation_routes_and_percent_encoded_aliases() {
        let Target::Room { address, via } =
            parse("matrix:roomid/abc:example.org?action=join&via=one.org&via=two.org").unwrap()
        else {
            panic!()
        };
        assert_eq!(address.as_str(), "!abc:example.org");
        assert_eq!(
            via.iter().map(|server| server.as_str()).collect::<Vec<_>>(),
            vec!["one.org", "two.org"]
        );
        let Target::Room { address, .. } =
            parse("https://matrix.to/#/%23room:example.org?via=example.org").unwrap()
        else {
            panic!()
        };
        assert_eq!(address.as_str(), "#room:example.org");
    }
    #[test]
    fn user_links_and_invalid_external_links() {
        assert!(matches!(
            parse("matrix:u/alice:example.org?action=chat"),
            Ok(Target::User(_))
        ));
        assert!(parse("https://example.org/#/#room:example.org").is_err());
        assert!(parse("matrix:roomid/abc:example.org?action=delete").is_err());
    }
}
