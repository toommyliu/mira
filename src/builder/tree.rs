use super::{Branch, Node, Step, StepId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Head,
    Otherwise,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub(crate) step: StepId,
    pub(crate) part: Part,
}

impl Anchor {
    pub(crate) fn head(step: StepId) -> Self {
        Self {
            step,
            part: Part::Head,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Start,
    After(Anchor),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Row<'a> {
    pub(crate) anchor: Anchor,
    pub(crate) step: &'a Step,
    pub(crate) depth: usize,
    pub(crate) number: Option<usize>,
    pub(crate) skipped: bool,
}

pub(crate) fn rows(steps: &[Step]) -> Vec<Row<'_>> {
    fn walk<'a>(
        steps: &'a [Step],
        depth: usize,
        skipped: bool,
        number: &mut usize,
        rows: &mut Vec<Row<'a>>,
    ) {
        for step in steps {
            *number += 1;
            let skipped = skipped || step.skipped;
            let row = |part, number| Row {
                anchor: Anchor {
                    step: step.id,
                    part,
                },
                step,
                depth,
                number,
                skipped,
            };
            rows.push(row(Part::Head, Some(*number)));
            let Some(main) = step.node.list(Branch::Main) else {
                continue;
            };
            walk(main, depth + 1, skipped, number, rows);
            if let Some(otherwise) = step.node.list(Branch::Otherwise) {
                rows.push(row(Part::Otherwise, None));
                walk(otherwise, depth + 1, skipped, number, rows);
            }
            rows.push(row(Part::End, None));
        }
    }
    let mut listed = Vec::new();
    walk(steps, 0, false, &mut 0, &mut listed);
    listed
}

struct Path {
    hops: Vec<(usize, Branch)>,
    index: usize,
}

fn path(steps: &[Step], id: StepId) -> Option<Path> {
    fn search(steps: &[Step], id: StepId, hops: &mut Vec<(usize, Branch)>) -> Option<usize> {
        for (index, step) in steps.iter().enumerate() {
            if step.id == id {
                return Some(index);
            }
            for branch in [Branch::Main, Branch::Otherwise] {
                let Some(list) = step.node.list(branch) else {
                    continue;
                };
                hops.push((index, branch));
                if let Some(found) = search(list, id, hops) {
                    return Some(found);
                }
                hops.pop();
            }
        }
        None
    }
    let mut hops = Vec::new();
    let index = search(steps, id, &mut hops)?;
    Some(Path { hops, index })
}

fn list_at<'a>(steps: &'a mut Vec<Step>, hops: &[(usize, Branch)]) -> &'a mut Vec<Step> {
    hops.iter().fold(steps, |list, (index, branch)| {
        list[*index]
            .node
            .list_mut(*branch)
            .expect("the path was found in this tree")
    })
}

pub(crate) fn find(steps: &[Step], id: StepId) -> Option<&Step> {
    let Path { hops, index } = path(steps, id)?;
    let list = hops.iter().fold(steps, |list, (index, branch)| {
        list[*index]
            .node
            .list(*branch)
            .expect("the path was found in this tree")
    });
    list.get(index)
}

pub(crate) fn find_mut(steps: &mut Vec<Step>, id: StepId) -> Option<&mut Step> {
    let Path { hops, index } = path(steps, id)?;
    list_at(steps, &hops).get_mut(index)
}

pub(crate) fn insert(steps: &mut Vec<Step>, place: Place, step: Step) -> bool {
    let anchor = match place {
        Place::Start => {
            steps.insert(0, step);
            return true;
        }
        Place::After(anchor) => anchor,
    };
    let Some(Path { mut hops, index }) = path(steps, anchor.step) else {
        return false;
    };
    let inside = |node: &Node| match anchor.part {
        Part::Head => node.list(Branch::Main).map(|_| Branch::Main),
        Part::Otherwise => node.list(Branch::Otherwise).map(|_| Branch::Otherwise),
        Part::End => None,
    };
    match inside(&list_at(steps, &hops)[index].node) {
        Some(branch) => {
            hops.push((index, branch));
            list_at(steps, &hops).insert(0, step);
        }
        None => list_at(steps, &hops).insert(index + 1, step),
    }
    true
}

pub(crate) struct Removed {
    pub(crate) step: Step,
    pub(crate) next: Option<StepId>,
}

pub(crate) fn remove(steps: &mut Vec<Step>, id: StepId) -> Option<Removed> {
    let Path { hops, index } = path(steps, id)?;
    let list = list_at(steps, &hops);
    let step = list.remove(index);
    let sibling = list
        .get(index)
        .or_else(|| list.get(index.checked_sub(1)?))
        .map(|step| step.id);
    let parent = || {
        let ((index, _), outer) = hops.split_last()?;
        Some(list_at(steps, outer)[*index].id)
    };
    let next = sibling.or_else(parent);
    Some(Removed { step, next })
}

pub(crate) fn duplicate(steps: &mut Vec<Step>, id: StepId) -> Option<StepId> {
    let Path { hops, index } = path(steps, id)?;
    let list = list_at(steps, &hops);
    let copy = list[index].copy();
    let copied = copy.id;
    list.insert(index + 1, copy);
    Some(copied)
}

pub(crate) fn move_row(steps: &mut Vec<Step>, from: usize, to: usize) -> Option<StepId> {
    let listed: Vec<Anchor> = rows(steps).iter().map(|row| row.anchor).collect();
    let id = listed.get(from).filter(|row| row.part == Part::Head)?.step;
    let last = listed
        .iter()
        .rposition(|row| row.step == id)
        .expect("a step has a head row");
    let landing = match to {
        to if to == from => return None,
        to if to < from => to.checked_sub(1),
        to if to <= last => Some(last + 1),
        to => Some(to),
    };
    let place = match landing {
        None => Place::Start,
        Some(after) => Place::After(*listed.get(after)?),
    };
    let step = remove(steps, id)?.step;
    insert(steps, place, step).then_some(id)
}
