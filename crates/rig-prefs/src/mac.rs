//! All CoreFoundation FFI lives here.

use crate::Scope;
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::date::CFDate;
use core_foundation::dictionary::{CFDictionary, CFMutableDictionary};
use core_foundation::number::CFNumber;
use core_foundation::propertylist::{CFPropertyList, CFPropertyListSubClass};
use core_foundation::string::CFString;
use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::number::CFNumberIsFloatType;
use core_foundation_sys::preferences::*;
use core_foundation_sys::string::CFStringRef;
use rig_model::Value;
use std::collections::BTreeMap;

fn app_id(domain: &str) -> CFString {
    if domain == "NSGlobalDomain" || domain == "-g" || domain == "-globalDomain" {
        // SAFETY: a static CFString exported by CoreFoundation.
        unsafe { CFString::wrap_under_get_rule(kCFPreferencesAnyApplication) }
    } else {
        CFString::new(domain)
    }
}

fn host(scope: Scope) -> CFStringRef {
    // SAFETY: static CFStrings exported by CoreFoundation.
    unsafe { if scope.current_host { kCFPreferencesCurrentHost } else { kCFPreferencesAnyHost } }
}

fn user() -> CFStringRef {
    // SAFETY: as above.
    unsafe { kCFPreferencesCurrentUser }
}

/// The value at `domain`/`key`, or `None` if unset.
pub fn read(domain: &str, key: &str, scope: Scope) -> Option<Value> {
    let app = app_id(domain);
    let key = CFString::new(key);
    // SAFETY: valid CFStrings; the result follows the create rule (we own it) or is null.
    let r = unsafe { CFPreferencesCopyValue(key.as_concrete_TypeRef(), app.as_concrete_TypeRef(), user(), host(scope)) };
    if r.is_null() {
        return None;
    }
    let plist = unsafe { CFPropertyList::wrap_under_create_rule(r) };
    from_cf(&plist)
}

/// Sets `domain`/`key` to `value`, or removes it for `None`, and flushes to disk.
pub fn write(domain: &str, key: &str, value: Option<&Value>, scope: Scope) -> Result<(), String> {
    let app = app_id(domain);
    let cf_key = CFString::new(key);
    let cf_value = value.map(to_cf).transpose()?;
    let value_ref = cf_value.as_ref().map_or(std::ptr::null(), |v| v.as_concrete_TypeRef());
    // SAFETY: valid CFStrings and property list (or null to remove).
    let ok = unsafe {
        CFPreferencesSetValue(cf_key.as_concrete_TypeRef(), value_ref, app.as_concrete_TypeRef(), user(), host(scope));
        CFPreferencesSynchronize(app.as_concrete_TypeRef(), user(), host(scope))
    };
    if ok == 0 { Err(format!("could not save preferences for {domain} (is the domain writable?)")) } else { Ok(()) }
}

/// The keys set in a domain.
pub fn keys(domain: &str, scope: Scope) -> Vec<String> {
    let app = app_id(domain);
    // SAFETY: valid CFStrings; create rule result or null.
    let r = unsafe { CFPreferencesCopyKeyList(app.as_concrete_TypeRef(), user(), host(scope)) };
    strings(r)
}

/// Every preference domain with values for the current user.
pub fn domains(scope: Scope) -> Vec<String> {
    // SAFETY: deprecated since 10.9 but still the only listing API, and still works; create rule result or null.
    #[allow(deprecated)]
    let r = unsafe { CFPreferencesCopyApplicationList(user(), host(scope)) };
    strings(r).into_iter().map(|d| if d == "kCFPreferencesAnyApplication" || d == ".GlobalPreferences" { "NSGlobalDomain".to_string() } else { d }).collect()
}

fn strings(r: CFArrayRef) -> Vec<String> {
    if r.is_null() {
        return Vec::new();
    }
    // SAFETY: an owned CFArray (create rule).
    let arr: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(r) };
    arr.iter().filter_map(|t| t.downcast::<CFString>().map(|s| s.to_string())).collect()
}

fn from_cf(p: &CFPropertyList) -> Option<Value> {
    if let Some(b) = p.downcast::<CFBoolean>() {
        return Some(Value::Bool(b.into()));
    }
    if let Some(n) = p.downcast::<CFNumber>() {
        // SAFETY: a valid CFNumber.
        let is_float = unsafe { CFNumberIsFloatType(n.as_concrete_TypeRef()) } != 0;
        return if is_float { n.to_f64().map(Value::Float) } else { n.to_i64().map(Value::Int) };
    }
    if let Some(s) = p.downcast::<CFString>() {
        return Some(Value::String(s.to_string()));
    }
    if let Some(d) = p.downcast::<CFData>() {
        return Some(Value::Data(d.bytes().to_vec()));
    }
    if let Some(d) = p.downcast::<CFDate>() {
        return Some(Value::Date(d.abs_time()));
    }
    if let Some(a) = p.downcast::<CFArray>() {
        let items = a.get_all_values().into_iter().map(|ptr| {
            // SAFETY: elements of a property-list array are property lists; get rule (array keeps ownership).
            let item = unsafe { CFPropertyList::wrap_under_get_rule(ptr) };
            from_cf(&item)
        });
        return items.collect::<Option<Vec<_>>>().map(Value::Array);
    }
    if let Some(d) = p.downcast::<CFDictionary>() {
        let (ks, vs) = d.get_keys_and_values();
        let mut out = BTreeMap::new();
        for (k, v) in ks.into_iter().zip(vs) {
            // SAFETY: entries of a property-list dictionary; get rule.
            let key = unsafe { CFType::wrap_under_get_rule(k) }.downcast::<CFString>()?.to_string();
            let value = from_cf(&unsafe { CFPropertyList::wrap_under_get_rule(v) })?;
            out.insert(key, value);
        }
        return Some(Value::Dict(out));
    }
    None
}

fn to_cf(v: &Value) -> Result<CFPropertyList, String> {
    Ok(match v {
        Value::Bool(b) => CFBoolean::from(*b).into_CFPropertyList(),
        Value::Int(i) => CFNumber::from(*i).into_CFPropertyList(),
        Value::Float(f) => CFNumber::from(*f).into_CFPropertyList(),
        Value::String(s) => CFString::new(s).into_CFPropertyList(),
        Value::Data(d) => CFData::from_buffer(d).into_CFPropertyList(),
        Value::Date(t) => CFDate::new(*t).into_CFPropertyList(),
        Value::Array(items) => {
            let items = items.iter().map(to_cf).collect::<Result<Vec<_>, _>>()?;
            let types: Vec<CFType> = items.iter().map(|i| i.as_CFType()).collect();
            let arr = CFArray::from_CFTypes(&types).into_untyped();
            arr.into_CFPropertyList()
        }
        Value::Dict(map) => {
            let mut dict: CFMutableDictionary<CFString, CFType> = CFMutableDictionary::new();
            for (k, v) in map {
                let value = to_cf(v)?;
                dict.add(&CFString::new(k), &value.as_CFType());
            }
            dict.to_immutable().to_untyped().into_CFPropertyList()
        }
    })
}
