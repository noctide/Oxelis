#![allow(non_upper_case_globals)]
//! UI Automation provider: the page is one window with nothing but pixels, so the accessibility tree
//! has to be published by hand. `render()` leaves a flat list of items (name, role, rectangle, state);
//! this file serves that list to UIA clients (Narrator, Accessibility Insights) as a root with children.
use std::sync::{Arc, Mutex};

use crate::win::Kind;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_ACC: u32 = 0x8000 + 77; // WM_APP + 77

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Text,
    Nav,
    Toggle,
    Seg,
    Button,
}

#[derive(Clone)]
pub struct Item {
    pub kind: Kind,
    pub role: Role,
    pub name: String,
    pub rect: (f32, f32, f32, f32),
    pub on: bool,
    pub focus: bool,
}

#[derive(Default)]
pub struct State {
    page: usize,
    next_id: usize,
    items: Vec<(usize, Item)>,
}

impl State {
    // A provider can outlive a repaint. Keep its identity across state changes, but never let
    // an old provider operate the next control that happens to occupy its position.
    pub fn publish(&mut self, page: usize, items: Vec<Item>) {
        let old = std::mem::take(&mut self.items);
        for (i, item) in items.into_iter().enumerate() {
            let previous = match item.role {
                Role::Nav => old.iter().find(|(_, prev)| prev.kind == item.kind),
                _ if self.page != page => None,
                Role::Text => old.get(i).filter(|(_, prev)| prev.kind == item.kind),
                // Adding a plugin page can move controls below the navigation. A button
                // changing from Remove to Confirm or Get to Manage is a new action.
                _ => old.iter().find(|(_, prev)| {
                    prev.kind == item.kind && match item.kind {
                        Kind::MRemove(_) => prev.name == item.name,
                        _ => true,
                    }
                }),
            };
            let id = previous.map(|(id, _)| *id).unwrap_or_else(|| {
                self.next_id += 1;
                self.next_id
            });
            self.items.push((id, item));
        }
        self.page = page;
    }

    pub fn invalidate(&mut self, matches: impl Fn(Kind) -> bool) {
        self.items.retain(|(_, item)| !matches(item.kind));
    }

    fn index(&self, id: usize) -> Option<usize> {
        self.items.iter().position(|(current, _)| id == *current)
    }

    pub fn action(&self, id: usize) -> Option<Kind> {
        let item = &self.items[self.index(id)?].1;
        (item.role != Role::Text).then_some(item.kind)
    }
}

pub type Shared = Arc<Mutex<State>>;

#[derive(Clone)]
struct Ctx {
    hwnd: HWND,
    st: Shared,
}

impl Ctx {
    fn screen_rect(&self, r: (f32, f32, f32, f32)) -> UiaRect {
        let mut p = POINT { x: r.0 as i32, y: r.1 as i32 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        UiaRect { left: p.x as f64, top: p.y as f64, width: r.2 as f64, height: r.3 as f64 }
    }
    fn fragment(&self, item: Option<&(usize, Item)>) -> Result<IRawElementProviderFragment> {
        let &(id, _) = item.ok_or_else(Error::empty)?;
        Ok(ComObject::new(Elem { cx: self.clone(), id }).to_interface())
    }
}

fn unavailable() -> Error {
    Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn runtime_id(parts: &[i32]) -> *mut SAFEARRAY {
    unsafe {
        let sa = SafeArrayCreateVector(VT_I4, 0, parts.len() as u32);
        for (i, v) in parts.iter().enumerate() {
            let _ = SafeArrayPutElement(sa, &(i as i32), v as *const i32 as *const _);
        }
        sa
    }
}

pub fn root(hwnd: HWND, st: Shared) -> IRawElementProviderSimple {
    ComObject::new(Root { cx: Ctx { hwnd, st } }).to_interface()
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct Root {
    cx: Ctx,
}

impl IRawElementProviderSimple_Impl for Root_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _id: UIA_PATTERN_ID) -> Result<IUnknown> {
        Err(Error::empty())
    }
    fn GetPropertyValue(&self, _id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        Ok(VARIANT::default())
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        unsafe { UiaHostProviderFromHwnd(self.cx.hwnd) }
    }
}

impl IRawElementProviderFragment_Impl for Root_Impl {
    fn Navigate(&self, dir: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let state = self.cx.st.lock().map_err(|_| unavailable())?;
        self.cx.fragment(match dir {
            NavigateDirection_FirstChild => state.items.first(),
            NavigateDirection_LastChild => state.items.last(),
            _ => None,
        })
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(UiaRect::default())
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        ComObject::new(Root { cx: self.cx.clone() }).to_interface::<IRawElementProviderFragmentRoot>().cast()
    }
}

impl IRawElementProviderFragmentRoot_Impl for Root_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut p = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(self.cx.hwnd, &mut p);
        }
        let (cx, cy) = (x as f32 - p.x as f32, y as f32 - p.y as f32);
        let st = self.cx.st.lock().map_err(|_| Error::empty())?;
        // later items are drawn on top of earlier ones, and the controls come after their labels
        self.cx.fragment(st.items.iter().rfind(|(_, it)| {
            cx >= it.rect.0 && cx < it.rect.0 + it.rect.2 && cy >= it.rect.1 && cy < it.rect.1 + it.rect.3
        }))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let state = self.cx.st.lock().map_err(|_| unavailable())?;
        self.cx.fragment(state.items.iter().find(|(_, it)| it.focus))
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IToggleProvider, IInvokeProvider, ISelectionItemProvider)]
struct Elem {
    cx: Ctx,
    id: usize,
}

impl Elem {
    fn it(&self) -> Result<Item> {
        let state = self.cx.st.lock().map_err(|_| unavailable())?;
        let i = state.index(self.id).ok_or_else(unavailable)?;
        Ok(state.items[i].1.clone())
    }

    fn activate(&self, roles: &[Role]) -> Result<()> {
        if !roles.contains(&self.it()?.role) {
            return Err(Error::from(E_INVALIDARG));
        }
        unsafe { PostMessageW(Some(self.cx.hwnd), WM_ACC, WPARAM(self.id), LPARAM(0)) }
    }
}

impl IRawElementProviderSimple_Impl for Elem_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<IUnknown> {
        let it = self.it()?;
        match (id, it.role) {
            (UIA_TogglePatternId, Role::Toggle) => self.to_object().to_interface::<IToggleProvider>().cast(),
            (UIA_InvokePatternId, Role::Button) => self.to_object().to_interface::<IInvokeProvider>().cast(),
            (UIA_SelectionItemPatternId, Role::Nav | Role::Seg) => self.to_object().to_interface::<ISelectionItemProvider>().cast(),
            _ => Err(Error::empty()),
        }
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let state = self.cx.st.lock().map_err(|_| unavailable())?;
        let i = state.index(self.id).ok_or_else(unavailable)?;
        let it = &state.items[i].1;
        Ok(match id {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(it.name.as_str())),
            UIA_ControlTypePropertyId => VARIANT::from(match it.role {
                Role::Text => UIA_TextControlTypeId.0,
                Role::Nav => UIA_ListItemControlTypeId.0,
                Role::Toggle | Role::Button => UIA_ButtonControlTypeId.0,
                Role::Seg => UIA_RadioButtonControlTypeId.0,
            }),
            UIA_IsEnabledPropertyId | UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => VARIANT::from(true),
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(it.role != Role::Text),
            UIA_HasKeyboardFocusPropertyId => VARIANT::from(it.focus),
            UIA_AutomationIdPropertyId => VARIANT::from(BSTR::from(format!("item{i}"))),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Elem_Impl {
    fn Navigate(&self, dir: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let state = self.cx.st.lock().map_err(|_| unavailable())?;
        let i = state.index(self.id).ok_or_else(unavailable)?;
        match dir {
            NavigateDirection_Parent => ComObject::new(Root { cx: self.cx.clone() }).to_interface::<IRawElementProviderFragment>().cast(),
            NavigateDirection_NextSibling => self.cx.fragment(state.items.get(i + 1)),
            NavigateDirection_PreviousSibling if i > 0 => self.cx.fragment(state.items.get(i - 1)),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(runtime_id(&[0x2A, self.cx.hwnd.0 as isize as i32, self.id as i32]))
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(self.cx.screen_rect(self.it()?.rect))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        ComObject::new(Root { cx: self.cx.clone() }).to_interface::<IRawElementProviderFragmentRoot>().cast()
    }
}

impl IToggleProvider_Impl for Elem_Impl {
    fn Toggle(&self) -> Result<()> {
        self.activate(&[Role::Toggle])
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(if self.it()?.on { ToggleState_On } else { ToggleState_Off })
    }
}

impl IInvokeProvider_Impl for Elem_Impl {
    fn Invoke(&self) -> Result<()> {
        self.activate(&[Role::Button])
    }
}

impl ISelectionItemProvider_Impl for Elem_Impl {
    fn Select(&self) -> Result<()> {
        self.activate(&[Role::Nav, Role::Seg])
    }
    fn AddToSelection(&self) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }
    fn IsSelected(&self) -> Result<BOOL> {
        Ok(self.it()?.on.into())
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: Kind, role: Role, name: &str) -> Item {
        Item { kind, role, name: name.into(), rect: (0.0, 0.0, 10.0, 10.0), on: false, focus: false }
    }

    #[test]
    fn actions_follow_controls_across_relayout_but_not_across_plugin_pages() {
        let mut state = State::default();
        let nav = item(Kind::Nav(4), Role::Nav, "First");
        let choice = item(Kind::PChoice(2, 4), Role::Seg, "Five");
        state.publish(4, vec![nav.clone(), choice.clone()]);
        let nav_id = state.items[0].0;
        let choice_id = state.items[1].0;
        let mut selected = choice.clone();
        selected.on = true;
        state.publish(4, vec![nav.clone(), item(Kind::Chart, Role::Text, "Summary"), selected]);
        assert_eq!(state.action(choice_id), Some(Kind::PChoice(2, 4)));
        assert_eq!(state.action(state.items[1].0), None);
        state.publish(5, vec![nav, choice]);
        assert_eq!(state.action(nav_id), Some(Kind::Nav(4)));
        assert_eq!(state.action(choice_id), None);
    }

    #[test]
    fn queued_actions_cannot_confirm_removal_or_reach_a_replacement_row() {
        let mut state = State::default();
        let remove = item(Kind::MRemove(0), Role::Button, "Remove");
        let confirm = item(Kind::MRemove(0), Role::Button, "Confirm");
        state.publish(3, vec![remove]);
        let remove_id = state.items[0].0;
        state.publish(3, vec![confirm.clone()]);
        let confirm_id = state.items[0].0;
        assert_eq!(state.action(remove_id), None);
        assert_eq!(state.action(confirm_id), Some(Kind::MRemove(0)));
        state.invalidate(|kind| kind == Kind::MRemove(0));
        state.publish(3, vec![confirm]);
        assert_eq!(state.action(confirm_id), None);
        assert_eq!(state.action(usize::MAX), None);
    }
}
