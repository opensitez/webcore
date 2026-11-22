use std::{collections::{BTreeMap, VecDeque}, path::Path};

use reqwest::Url;

pub(super) const FIRST_POPUP: u32 = 1 << 31;

#[derive(Clone, Copy)]
pub(super) enum PopupNavigation {
    Initial,
    Push,
    Replace,
    Reload,
}

pub(super) enum PopupCommand {
    Load {
        id: u32,
        generation: u32,
        requested_url: Url,
        kind: PopupNavigation,
    },
    Close(u32),
}

struct PopupTarget {
    opener: Option<u32>,
    committed_url: Option<Url>,
    generation: u32,
    closed: bool,
}

#[derive(Default)]
pub(super) struct PopupRegistry {
    enabled: bool,
    allocated: u32,
    targets: BTreeMap<u32, PopupTarget>,
    pending: VecDeque<PopupCommand>,
}

impl PopupRegistry {
    pub(super) fn enable(&mut self) {
        self.enabled = true;
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn open(
        &mut self, opener: u32, current_url: &str, href: &str, noopener: bool,
    ) -> Result<Option<u32>, &'static str> {
        if !self.enabled {
            return Err("NotSupportedError");
        }
        let current = Url::parse(current_url).map_err(|_| "SyntaxError")?;
        let requested_url = resolve_target(&current, href)?;
        let id = FIRST_POPUP.checked_add(self.allocated).ok_or("QuotaExceededError")?;
        self.allocated = self.allocated.checked_add(1).ok_or("QuotaExceededError")?;
        self.targets.insert(id, PopupTarget {
            opener: (!noopener).then_some(opener),
            committed_url: None,
            generation: 0,
            closed: false,
        });
        self.pending.push_back(PopupCommand::Load {
            id, generation: 0, requested_url, kind: PopupNavigation::Initial,
        });
        Ok((!noopener).then_some(id))
    }

    pub(super) fn navigate(
        &mut self, id: u32, generation: u32, location: &str, href: Option<&str>, kind: PopupNavigation,
    ) -> Result<(), &'static str> {
        let target = self.targets.get(&id).filter(|target| !target.closed
            && target.generation == generation).ok_or("InvalidStateError")?;
        let committed = target.committed_url.as_ref().ok_or("InvalidStateError")?;
        let current = Url::parse(location).map_err(|_| "SyntaxError")?;
        if current.as_str().split('#').next() != committed.as_str().split('#').next() {
            return Err("SecurityError");
        }
        let requested_url = match href {
            Some(href) => resolve_target(&current, href)?,
            None => current,
        };
        self.pending.push_back(PopupCommand::Load { id, generation, requested_url, kind });
        Ok(())
    }

    pub(super) fn owner(&self, id: u32, generation: u32) -> Option<u32> {
        let target = self.targets.get(&id)?;
        (!target.closed && target.generation == generation).then_some(target.opener).flatten()
    }

    pub(super) fn active(&self, id: u32, generation: u32) -> bool {
        self.targets.get(&id).is_some_and(|target| !target.closed && target.generation == generation)
    }

    pub(super) fn commit(&mut self, id: u32, generation: u32, url: Url) -> Option<u32> {
        let target = self.targets.get_mut(&id)?;
        if target.closed || target.generation != generation {
            return None;
        }
        let next = generation.checked_add(1)?;
        target.committed_url = Some(url);
        target.generation = next;
        Some(next)
    }

    pub(super) fn closed(&self, id: u32) -> bool {
        self.targets.get(&id).is_none_or(|target| target.closed)
    }

    pub(super) fn close(&mut self, id: u32) {
        if let Some(target) = self.targets.get_mut(&id)
            && !target.closed
        {
            target.closed = true;
            self.pending.push_back(PopupCommand::Close(id));
        }
    }

    pub(super) fn next_command(&mut self) -> Option<PopupCommand> {
        self.pending.pop_front()
    }
}

fn resolve_target(current: &Url, href: &str) -> Result<Url, &'static str> {
    let target = current.join(href).map_err(|_| "SyntaxError")?;
    match target.scheme() {
        "http" | "https" | "file" => Ok(target),
        _ => Err("NotSupportedError"),
    }
}

pub(super) fn same_document_origin(first: &Url, second: &Url, local_root: Option<&Path>) -> bool {
    match (first.scheme(), second.scheme()) {
        ("http" | "https", "http" | "https") => first.origin() == second.origin(),
        ("file", "file") => local_root.is_some_and(|root| {
            let in_scope = |url: &Url| url.to_file_path().ok().and_then(|path| path.canonicalize().ok())
                .is_some_and(|path| path.starts_with(root));
            in_scope(first) && in_scope(second)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{PopupCommand, PopupNavigation, PopupRegistry, Url};

    #[test]
    fn popup_location_push_preserves_distinct_kind_and_generation() {
        let current = "https://opener.test/same?mode=old";
        let mut registry = PopupRegistry::default();
        registry.enable();
        let id = registry.open(0, current, current, false).unwrap().unwrap();
        assert!(matches!(registry.next_command(), Some(PopupCommand::Load { .. })));
        let generation = registry.commit(id, 0, Url::parse(current).unwrap()).unwrap();
        let target = Some("?mode=new#ready");
        assert_eq!(registry.navigate(id, 0, current, target, PopupNavigation::Push), Err("InvalidStateError"));
        registry.navigate(id, generation, current, target, PopupNavigation::Push).unwrap();
        let Some(PopupCommand::Load { generation: queued, requested_url, kind: PopupNavigation::Push, .. }) =
            registry.next_command()
        else { panic!("expected an authorized push"); };
        assert_eq!(queued, generation);
        assert_eq!(requested_url.as_str(), "https://opener.test/same?mode=new#ready");
        assert!(registry.next_command().is_none());
    }

    #[test]
    fn popup_reload_keeps_the_fragment_of_the_current_generation() {
        let url = "https://opener.test/same?mode=popup";
        let mut registry = PopupRegistry::default();
        registry.enable();
        let id = registry.open(0, "https://opener.test/", url, false).unwrap().unwrap();
        assert!(matches!(registry.next_command(), Some(PopupCommand::Load { .. })));
        let generation = registry.commit(id, 0, Url::parse(url).unwrap()).unwrap();
        assert_eq!(registry.navigate(id, generation, "https://other.test/same?mode=popup#ready", None, PopupNavigation::Reload),
            Err("SecurityError"));
        let current = format!("{url}#ready");
        registry.navigate(id, generation, &current, None, PopupNavigation::Reload).unwrap();
        let Some(PopupCommand::Load { requested_url, kind: PopupNavigation::Reload, .. }) = registry.next_command()
            else { panic!("expected one authorized reload"); };
        assert_eq!(requested_url.as_str(), current);
        let next = registry.commit(id, generation, requested_url).unwrap();
        assert_eq!(registry.navigate(id, generation, &current, None, PopupNavigation::Reload), Err("InvalidStateError"));
        registry.close(id);
        assert_eq!(registry.navigate(id, next, &current, None, PopupNavigation::Reload), Err("InvalidStateError"));
    }
}
