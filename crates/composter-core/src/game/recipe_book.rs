use composter_data::items;

use super::Game;
use crate::session::{GameMode, Hand, ViewUpdate};

impl Game {
    pub(super) fn send_initial_recipe_book(&mut self, player: usize) {
        let player = &mut self.players[player];
        let book = &player.recipe_book;
        let recipes = book
            .known
            .iter()
            .filter(|name| composter_data::recipe_book::known(name))
            .map(|name| (name.clone(), book.highlighted.contains(name)))
            .collect();
        let settings = book.settings;
        let tabs = book.furnace_tabs;
        // ServerRecipeBook.sendInitialRecipeBook: the settings precede the entries.
        player.send(ViewUpdate::RecipeBookSettings(settings));
        for (index, choice) in tabs.into_iter().enumerate() {
            if let Some((left_tab, layout)) = choice {
                player.send(ViewUpdate::FurnaceOptions {
                    book: index as u8 + 1,
                    left_tab,
                    filtering: settings[index + 1].1,
                    layout,
                });
            }
        }
        player.send(ViewUpdate::RecipeBookAdd {
            recipes,
            initial: true,
        });
    }

    pub(super) fn change_recipe_book(
        &mut self,
        player: usize,
        names: &[&str],
        unlock: bool,
    ) -> usize {
        let player_index = player;
        let allowed: Vec<&str> = if unlock {
            let uuid = self.players[player].profile.uuid;
            let mut kept = Vec::new();
            for &name in names {
                if self.players[player].recipe_book.known.contains(name) {
                    kept.push(name);
                    continue;
                }
                let mut event = crate::extension::Event::RecipeDiscover {
                    player: uuid,
                    recipe: name.to_owned(),
                    cancelled: false,
                };
                self.fire(&mut event);
                if !matches!(
                    event,
                    crate::extension::Event::RecipeDiscover {
                        cancelled: true,
                        ..
                    }
                ) {
                    kept.push(name);
                }
            }
            kept
        } else {
            names.to_vec()
        };
        let names = &allowed[..];
        let player = &mut self.players[player];
        let book = &mut player.recipe_book;
        let mut changed = Vec::new();
        for &name in names {
            if unlock {
                if book.known.insert(name.to_owned()) {
                    book.highlighted.insert(name.to_owned());
                    changed.push(name.to_owned());
                }
            } else if book.known.remove(name) {
                book.highlighted.remove(name);
                changed.push(name.to_owned());
            }
        }
        let count = changed.len();
        let unlocked = if unlock { changed.clone() } else { Vec::new() };
        if count > 0 {
            if unlock {
                player.send(ViewUpdate::RecipeBookAdd {
                    recipes: changed.into_iter().map(|name| (name, true)).collect(),
                    initial: false,
                });
            } else {
                player.send(ViewUpdate::RecipeBookRemove(changed));
            }
        }
        // `ServerRecipeBook.addRecipes` fires `recipe_unlocked` for every new recipe.
        for recipe in unlocked {
            let ctx = super::triggers::Ctx {
                recipe: Some(recipe),
                ..Default::default()
            };
            self.fire_trigger(player_index, "recipe_unlocked", &ctx);
        }
        count
    }

    /// `KnowledgeBookItem.use`: the book is used up first, then every recipe it names is learned
    /// (none when the list is empty or names a recipe that does not exist).
    pub(super) fn use_knowledge_book(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot]
            .as_ref()
            .filter(|s| items::name(s.item) == Some("minecraft:knowledge_book"))
        else {
            return false;
        };
        if self.players[i].game_mode == GameMode::Spectator {
            return false;
        }
        let recipes = crate::maps::recipes(stack);
        self.consume_hand_item(i, hand);
        let known: Vec<&str> = recipes
            .iter()
            .map(String::as_str)
            .filter(|n| composter_data::recipe_book::known(n))
            .collect();
        if !recipes.is_empty() && known.len() == recipes.len() {
            self.change_recipe_book(i, &known, true);
        }
        true
    }
}
