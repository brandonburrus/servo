use super::*;

#[test]
fn an_app_reads_the_records_of_a_stored_session() {
    at_home(
        "rpc::tests::inspecting::an_app_reads_the_records_of_a_stored_session",
        |root| async move {
            // Its folder is gone, which does not matter to who only reads.
            store_session(&root, STORED, "/no/such/folder");
            let mut other = Other::greeting(&app(&root)).await;
            let opened = other.call("inspect.open", json!({"id": STORED})).await;
            let handle = &opened["result"]["inspect"];
            assert_eq!(handle, "i1", "{opened}");
            let rows = &opened["result"]["browser"]["rows"];
            assert!(
                rows.as_array().is_some_and(|rows| rows.len() > 1),
                "{opened}"
            );

            let find = json!({"inspect": handle, "text": "TIDY the"});
            let found = other.call("inspect.find", find).await;
            let row = found["result"]["rows"][0].as_u64();
            let row = row.unwrap_or_else(|| panic!("found: {found}"));
            for (sheet, says) in [("details", "tidy the shed"), ("records", "msg_1")] {
                let read = json!({"inspect": handle, "row": row, "sheet": sheet});
                let read = other.call("inspect.read", read).await;
                let parts = read["result"]["parts"].to_string();
                assert!(parts.contains(says), "{read}");
            }
            let away = json!({"inspect": handle, "row": 9_000, "sheet": "details"});
            let away = other.call("inspect.read", away).await;
            assert!(away.get("error").is_none(), "{away}");

            for _ in 1..8 {
                let another = other.call("inspect.open", json!({"id": STORED})).await;
                assert!(another.get("error").is_none(), "{another}");
            }
            let refused = other.call("inspect.open", json!({"id": STORED})).await;
            assert_eq!(refused["error"]["data"]["code"], "too_many", "{refused}");
            let close = json!({"inspect": handle});
            let closed = other.call("inspect.close", close.clone()).await;
            assert_eq!(closed["result"], json!({}), "{closed}");
            let again = other.call("inspect.close", close).await;
            assert_eq!(again["error"]["data"]["code"], "not_open", "{again}");

            let missing = json!({"id": "20200101-000000-ffff"});
            let missing = other.call("inspect.open", missing).await;
            assert_eq!(missing["error"]["data"]["code"], "not_found", "{missing}");
            let opened = other.call("inspect.open", json!({"id": STORED})).await;
            assert_eq!(opened["result"]["inspect"], "i10", "{opened}");
            assert!(
                !root
                    .join("home/.servo/sessions")
                    .join(STORED)
                    .join("lock")
                    .exists()
            );
        },
    );
}
