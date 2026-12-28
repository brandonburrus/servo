use super::variable;

#[test]
fn a_secret_comes_in_a_variable_of_its_name() {
    assert_eq!(variable("shop-token"), "SHOP_TOKEN");
    assert_eq!(variable("GH_TOKEN2"), "GH_TOKEN2");
}
