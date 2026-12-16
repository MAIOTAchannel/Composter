//! Book edits of a Bedrock client (`BookEditPacket`). The client edits one page at a time; the
//! core takes the whole text of the book, so the edit is applied to the pages of the book the
//! client holds in the slot and the result is handed over as one [`composter_core::session::ClientAction::EditBook`].

use composter_bedrock_protocol::packets::BookEditAction;
use composter_core::session::ItemStack;
use composter_nbt::Tag;

/// Most pages of a book (`WritableBookContent.MAX_PAGES`).
const MAX_PAGES: usize = 100;

/// The pages of the writable book `stack`.
pub(crate) fn pages_of(stack: &ItemStack) -> Vec<String> {
    let Some(Tag::Compound(content)) =
        composter_core::item_wire::component(stack, "minecraft:writable_book_content")
    else {
        return Vec::new();
    };
    let Some(Tag::List(pages)) = content.get("pages") else {
        return Vec::new();
    };
    pages
        .iter()
        .filter_map(|page| match page {
            Tag::String(text) => Some(text.clone()),
            Tag::Compound(c) => c.get_str("raw").map(str::to_owned),
            _ => None,
        })
        .collect()
}

/// The pages after `action` and, when the action signs the book, its title. `None` when the
/// action does not fit the book.
pub(crate) fn apply(
    mut pages: Vec<String>,
    action: &BookEditAction,
) -> Option<(Vec<String>, Option<String>)> {
    match action {
        BookEditAction::ReplacePage { page, text, .. } => {
            let page = usize::from(*page);
            if page >= MAX_PAGES {
                return None;
            }
            if pages.len() <= page {
                pages.resize(page + 1, String::new());
            }
            pages[page] = text.clone();
        }
        BookEditAction::AddPage { page, text, .. } => {
            let page = usize::from(*page).min(pages.len());
            if pages.len() >= MAX_PAGES {
                return None;
            }
            pages.insert(page, text.clone());
        }
        BookEditAction::DeletePage { page } => {
            let page = usize::from(*page);
            if page >= pages.len() {
                return None;
            }
            pages.remove(page);
        }
        BookEditAction::SwapPages { page, other } => {
            let (a, b) = (usize::from(*page), usize::from(*other));
            if a >= pages.len() || b >= pages.len() {
                return None;
            }
            pages.swap(a, b);
        }
        BookEditAction::Sign { title, .. } => return Some((pages, Some(title.clone()))),
    }
    Some((pages, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn replace_extends_and_swap_delete_check_bounds() {
        let replace = BookEditAction::ReplacePage {
            page: 2,
            text: "c".into(),
            photo: String::new(),
        };
        assert_eq!(
            apply(pages(&["a"]), &replace),
            Some((pages(&["a", "", "c"]), None))
        );
        assert_eq!(
            apply(
                pages(&["a", "b"]),
                &BookEditAction::SwapPages { page: 0, other: 1 }
            ),
            Some((pages(&["b", "a"]), None))
        );
        assert_eq!(
            apply(
                pages(&["a"]),
                &BookEditAction::SwapPages { page: 0, other: 1 }
            ),
            None
        );
        assert_eq!(
            apply(pages(&["a", "b"]), &BookEditAction::DeletePage { page: 0 }),
            Some((pages(&["b"]), None))
        );
        assert_eq!(
            apply(pages(&["a"]), &BookEditAction::DeletePage { page: 5 }),
            None
        );
    }

    #[test]
    fn add_inserts_and_sign_carries_the_title() {
        let add = BookEditAction::AddPage {
            page: 1,
            text: "x".into(),
            photo: String::new(),
        };
        assert_eq!(
            apply(pages(&["a", "b"]), &add),
            Some((pages(&["a", "x", "b"]), None))
        );
        let sign = BookEditAction::Sign {
            title: "T".into(),
            author: "A".into(),
            xuid: String::new(),
        };
        assert_eq!(
            apply(pages(&["a"]), &sign),
            Some((pages(&["a"]), Some("T".into())))
        );
    }
}
