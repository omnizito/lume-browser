use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
};

pub fn filter_engine() -> Engine {
    let mut filters = FilterSet::new(false);
    for list in [
        include_str!("../filters/easylist.txt"),
        include_str!("../filters/easyprivacy.txt"),
    ] {
        filters.add_filter_list(list.to_owned(), ParseOptions::default());
    }
    Engine::new_with_filter_set(filters)
}
