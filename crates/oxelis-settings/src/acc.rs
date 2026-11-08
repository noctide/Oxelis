#![allow(non_upper_case_globals)]
//! UI Automation provider: the page is one window with nothing but pixels, so the accessibility tree
//! has to be published by hand. `render()` leaves a flat list of items (name, role, rectangle, state);
//! this file serves that list to UIA clients (Narrator, Accessibility Insights) as a root with children.
use std::sync::{Arc, Mutex};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_ACC: u32 = 0x8000 + 77; // WM_APP + 77
pub const ACT_NAV: usize = 1;
pub const ACT_TOGGLE: usize = 2;
pub const ACT_SEG: usize = 3;
pub const ACT_PRESS: usize = 4;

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
    pub role: Role,
    pub name: String,
    pub rect: (f32, f32, f32, f32),
    pub on: bool,
    pub focus: bool,
    /// index of the control in its own group (nav row, toggle, language segment)
    pub idx: usize,
}

#[derive(Default)]
pub struct State {
    pub items: Vec<Item>,
}

pub type Shared = Arc<Mutex<State>>;

#[derive(Clone)]
struct Ctx {
    hwnd: HWND,
    st: Shared,
}

impl Ctx {
    fn get(&self, i: usize) -> Option<Item> {
        self.st.lock().ok()?.items.get(i).cloned()
    }
    fn len(&self) -> usize {
        self.st.lock().map_or(0, |s| s.items.len())
    }
    fn screen_rect(&self, r: (f32, f32, f32, f32)) -> UiaRect {
        let mut p = POINT { x: r.0 as i32, y: r.1 as i32 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        UiaRect { left: p.x as f64, top: p.y as f64, width: r.2 as f64, height: r.3 as f64 }
    }
    fn post(&self, act: usize, idx: usize) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_ACC, WPARAM(act), LPARAM(idx as isize));
        }
    }
    fn item(&self, i: usize) -> IRawElementProviderSimple {
        ComObject::new(Elem { cx: self.clone(), i }).to_interface()
    }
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
        let n = self.cx.len();
        let i = match dir {
            NavigateDirection_FirstChild if n > 0 => 0,
            NavigateDirection_LastChild if n > 0 => n - 1,
            _ => return Err(Error::empty()),
        };
        self.cx.item(i).cast()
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
        let hit = st.items.iter().rposition(|it| cx >= it.rect.0 && cx < it.rect.0 + it.rect.2 && cy >= it.rect.1 && cy < it.rect.1 + it.rect.3);
        drop(st);
        match hit {
            Some(i) => self.cx.item(i).cast(),
            None => Err(Error::empty()),
        }
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let f = self.cx.st.lock().map_err(|_| Error::empty())?.items.iter().position(|i| i.focus);
        match f {
            Some(i) => self.cx.item(i).cast(),
            None => Err(Error::empty()),
        }
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IToggleProvider, IInvokeProvider, ISelectionItemProvider)]
struct Elem {
    cx: Ctx,
    i: usize,
}

impl Elem {
    fn it(&self) -> Result<Item> {
        self.cx.get(self.i).ok_or_else(|| Error::from(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)))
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
        let it = self.it()?;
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
            UIA_AutomationIdPropertyId => VARIANT::from(BSTR::from(format!("item{}", self.i))),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for Elem_Impl {
    fn Navigate(&self, dir: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let n = self.cx.len();
        let i = self.i;
        match dir {
            NavigateDirection_Parent => ComObject::new(Root { cx: self.cx.clone() }).to_interface::<IRawElementProviderFragment>().cast(),
            NavigateDirection_NextSibling if i + 1 < n => self.cx.item(i + 1).cast(),
            NavigateDirection_PreviousSibling if i > 0 => self.cx.item(i - 1).cast(),
            _ => Err(Error::empty()),
        }
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(runtime_id(&[0x2A, self.cx.hwnd.0 as isize as i32, self.i as i32 + 1]))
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
        let it = self.it()?;
        self.cx.post(ACT_TOGGLE, it.idx);
        Ok(())
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(if self.it()?.on { ToggleState_On } else { ToggleState_Off })
    }
}

impl IInvokeProvider_Impl for Elem_Impl {
    fn Invoke(&self) -> Result<()> {
        self.cx.post(ACT_PRESS, 0);
        Ok(())
    }
}

impl ISelectionItemProvider_Impl for Elem_Impl {
    fn Select(&self) -> Result<()> {
        let it = self.it()?;
        self.cx.post(if it.role == Role::Nav { ACT_NAV } else { ACT_SEG }, it.idx);
        Ok(())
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
