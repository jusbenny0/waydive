//! UI Automation on one worker thread. COM interface pointers are not `Send`,
//! but `Platform` must be, so the thread owns COM, the UIA client and the
//! elements of the last snapshot; callers send it closures over a channel.

use std::sync::mpsc;
use std::time::Duration;

use waydive_core::controller::PResult;
use waydive_core::geometry::Rect;
use waydive_core::tree::RawNode;
use waydive_core::win::{uia_raw_node, UiaProps};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::{VariantClear, VariantToBoolean, VariantToInt32, VARIANT, VT_BSTR};
use windows::Win32::UI::Accessibility::*;
use windows::core::{Interface, BSTR};

/// Most raw elements read per window (a folder with thousands of files would
/// otherwise take seconds); the shown list is capped lower anyway.
const MAX_RAW: usize = 4000;

pub struct Uia {
    auto: IUIAutomation,
    req: IUIAutomationCacheRequest,
    /// Elements of the last snapshot; a node's handle is `uia:<index>`.
    elems: Vec<IUIAutomationElement>,
}

type Job = Box<dyn FnOnce(&mut Uia) + Send>;

pub struct Worker {
    tx: mpsc::Sender<Job>,
}

impl Worker {
    pub fn start() -> PResult<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<PResult<()>>();
        std::thread::Builder::new()
            .name("waydive-uia".into())
            .spawn(move || {
                let uia = unsafe { Uia::new() };
                match uia {
                    Ok(mut u) => {
                        let _ = ready_tx.send(Ok(()));
                        while let Ok(job) = rx.recv() {
                            job(&mut u);
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|_| "UI Automation thread died".to_string())??;
        Ok(Self { tx })
    }

    /// Run `f` on the UIA thread. A hung app can block UIA calls; after 20 s
    /// the caller gets an error (the thread may stay blocked until the app answers).
    pub fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Uia) -> R + Send + 'static) -> PResult<R> {
        let (rtx, rrx) = mpsc::channel();
        self.tx
            .send(Box::new(move |u| {
                let _ = rtx.send(f(u));
            }))
            .map_err(|_| "UI Automation thread is gone".to_string())?;
        rrx.recv_timeout(Duration::from_secs(20)).map_err(|_| "UI Automation did not answer in 20 s (is the app hung?)".to_string())
    }
}

const PROPS: &[UIA_PROPERTY_ID] = &[
    UIA_NamePropertyId,
    UIA_ControlTypePropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_IsEnabledPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_ValueIsReadOnlyPropertyId,
    UIA_ValueValuePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
];

fn prop(el: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<VARIANT> {
    unsafe { el.GetCachedPropertyValue(id).ok() }
}

fn v_bool(el: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<bool> {
    let mut v = prop(el, id)?;
    let r = unsafe { VariantToBoolean(&v) }.ok().map(|b| b.as_bool());
    let _ = unsafe { VariantClear(&mut v) };
    r
}

fn v_i32(el: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<i32> {
    let mut v = prop(el, id)?;
    let r = unsafe { VariantToInt32(&v) }.ok();
    let _ = unsafe { VariantClear(&mut v) };
    r
}

fn v_str(el: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> String {
    let Some(mut v) = prop(el, id) else { return String::new() };
    let s = unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt == VT_BSTR { inner.Anonymous.bstrVal.to_string() } else { String::new() }
    };
    let _ = unsafe { VariantClear(&mut v) };
    s
}

impl Uia {
    unsafe fn new() -> PResult<Self> {
        unsafe { Self::init() }
    }

    unsafe fn init() -> PResult<Self> {
        unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|e| format!("COM: {e}"))?;
        let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("UI Automation: {e}"))?;
        let req = auto.CreateCacheRequest().map_err(|e| e.to_string())?;
        for &p in PROPS {
            req.AddProperty(p).map_err(|e| e.to_string())?;
        }
        req.SetTreeScope(TreeScope_Subtree).map_err(|e| e.to_string())?;
        req.SetTreeFilter(&auto.ControlViewCondition().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(Self { auto, req, elems: vec![] })
        }
    }

    fn props(el: &IUIAutomationElement) -> UiaProps {
        let rect = unsafe { el.CachedBoundingRectangle() }
            .ok()
            .map(|r| Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64));
        let has = |id| v_bool(el, id).unwrap_or(false);
        UiaProps {
            control_type: unsafe { el.CachedControlType() }.map(|t| t.0).unwrap_or(0),
            name: unsafe { el.CachedName() }.map(|b| b.to_string()).unwrap_or_default(),
            rect,
            offscreen: unsafe { el.CachedIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(true),
            enabled: unsafe { el.CachedIsEnabled() }.map(|b| b.as_bool()).unwrap_or(false),
            focused: unsafe { el.CachedHasKeyboardFocus() }.map(|b| b.as_bool()).unwrap_or(false),
            password: unsafe { el.CachedIsPassword() }.map(|b| b.as_bool()).unwrap_or(false),
            keyboard_focusable: unsafe { el.CachedIsKeyboardFocusable() }.map(|b| b.as_bool()).unwrap_or(false),
            value_editable: has(UIA_IsValuePatternAvailablePropertyId) && !v_bool(el, UIA_ValueIsReadOnlyPropertyId).unwrap_or(true),
            value: if has(UIA_IsValuePatternAvailablePropertyId) { v_str(el, UIA_ValueValuePropertyId) } else { String::new() },
            toggle: if has(UIA_IsTogglePatternAvailablePropertyId) { v_i32(el, UIA_ToggleToggleStatePropertyId) } else { None },
            expand: if has(UIA_IsExpandCollapsePatternAvailablePropertyId) { v_i32(el, UIA_ExpandCollapseExpandCollapseStatePropertyId) } else { None },
            selected: if has(UIA_IsSelectionItemPatternAvailablePropertyId) { v_bool(el, UIA_SelectionItemIsSelectedPropertyId) } else { None },
            invoke: has(UIA_IsInvokePatternAvailablePropertyId),
        }
    }

    fn build(&mut self, el: IUIAutomationElement, frame: &Rect, depth: u32) -> RawNode {
        let p = Self::props(&el);
        let handle = format!("uia:{}", self.elems.len());
        let mut node = uia_raw_node(&p, frame, handle);
        let kids = unsafe { el.GetCachedChildren() }.ok();
        self.elems.push(el);
        if let Some(arr) = kids {
            let n = unsafe { arr.Length() }.unwrap_or(0);
            for i in 0..n {
                if self.elems.len() >= MAX_RAW || depth > 60 {
                    break;
                }
                if let Ok(c) = unsafe { arr.GetElement(i) } {
                    let child = self.build(c, frame, depth + 1);
                    node.children.push(child);
                }
            }
        }
        node
    }

    /// Raw trees of the window and of its open popup menus (in screen space
    /// relative to `frame`, so popups map back to the right pixels).
    pub fn read(&mut self, hwnd: isize, popups: &[isize], frame: Rect) -> PResult<(RawNode, Vec<RawNode>)> {
        self.elems.clear();
        let read_one = |me: &mut Self, h: isize| -> PResult<RawNode> {
            let el = unsafe { me.auto.ElementFromHandle(super::wins::hwnd(h)) }.map_err(|e| format!("UI Automation cannot read this window: {e}"))?;
            let el = unsafe { el.BuildUpdatedCache(&me.req) }.map_err(|e| format!("UI Automation: {e}"))?;
            Ok(me.build(el, &frame, 0))
        };
        let mut pops = vec![];
        for &p in popups {
            if let Ok(n) = read_one(self, p) {
                pops.push(n);
            }
        }
        let top = read_one(self, hwnd)?;
        Ok((top, pops))
    }

    fn elem(&self, handle: &str) -> Option<IUIAutomationElement> {
        let i: usize = handle.strip_prefix("uia:")?.parse().ok()?;
        self.elems.get(i).cloned()
    }

    fn pattern<T: Interface>(el: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
        unsafe { el.GetCurrentPatternAs::<T>(id) }.ok()
    }

    /// Invoke, toggle, select or expand/collapse; returns the action used.
    pub fn default_action(&self, handle: &str) -> Option<String> {
        let el = self.elem(handle)?;
        unsafe {
            if let Some(p) = Self::pattern::<IUIAutomationInvokePattern>(&el, UIA_InvokePatternId) {
                if p.Invoke().is_ok() {
                    return Some("click".into());
                }
            }
            if let Some(p) = Self::pattern::<IUIAutomationTogglePattern>(&el, UIA_TogglePatternId) {
                if p.Toggle().is_ok() {
                    return Some("toggle".into());
                }
            }
            if let Some(p) = Self::pattern::<IUIAutomationSelectionItemPattern>(&el, UIA_SelectionItemPatternId) {
                if p.Select().is_ok() {
                    return Some("select".into());
                }
            }
            if let Some(p) = Self::pattern::<IUIAutomationExpandCollapsePattern>(&el, UIA_ExpandCollapsePatternId) {
                let expanded = p.CurrentExpandCollapseState().is_ok_and(|s| s == ExpandCollapseState_Expanded);
                let r = if expanded { p.Collapse() } else { p.Expand() };
                if r.is_ok() {
                    return Some(if expanded { "collapse" } else { "expand" }.into());
                }
            }
        }
        None
    }

    pub fn focus(&self, handle: &str) -> bool {
        self.elem(handle).is_some_and(|el| unsafe { el.SetFocus() }.is_ok())
    }

    /// Like AT-SPI insert: only into an empty field (SetValue replaces the
    /// whole value); otherwise the caller types instead.
    pub fn set_value_if_empty(&self, handle: &str, text: &str) -> bool {
        let Some(el) = self.elem(handle) else { return false };
        let Some(p) = Self::pattern::<IUIAutomationValuePattern>(&el, UIA_ValuePatternId) else { return false };
        unsafe {
            if p.CurrentIsReadOnly().is_ok_and(|r| r.as_bool()) || !p.CurrentValue().is_ok_and(|v| v.is_empty()) {
                return false;
            }
            p.SetValue(&BSTR::from(text)).is_ok()
        }
    }
}
