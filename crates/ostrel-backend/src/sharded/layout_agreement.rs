use crate::Result;

pub(crate) fn agreed_layout(found: &[Option<u32>]) -> Result<Option<u32>> {
    let _ = found;
    unimplemented!()
}

#[cfg(test)]
#[path = "layout_agreement_test.rs"]
mod layout_agreement_test;
