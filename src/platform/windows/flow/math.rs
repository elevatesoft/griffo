use std::{ffi::c_void, ops::Range};

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{BOOL, IUnknown, Ref, Result},
};
use windows_core::implement;

use crate::math::Drawing;

#[implement(IDWriteInlineObject)]
struct Space(DWRITE_INLINE_OBJECT_METRICS);

impl IDWriteInlineObject_Impl for Space_Impl {
    fn Draw(
        &self,
        _: *const c_void,
        _: Ref<IDWriteTextRenderer>,
        _: f32,
        _: f32,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(self.0)
    }

    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(DWRITE_OVERHANG_METRICS::default())
    }

    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        unsafe {
            *before = DWRITE_BREAK_CONDITION_NEUTRAL;
            *after = DWRITE_BREAK_CONDITION_NEUTRAL;
        }
        Ok(())
    }
}

pub(in crate::platform::windows) struct Formula {
    pub source: Range<usize>,
    pub x: f32,
    pub baseline: f32,
    pub drawing: Drawing,
    display: bool,
}

impl Formula {
    pub(super) fn new(source: Range<usize>, drawing: Drawing, display: bool) -> Self {
        Self {
            source,
            x: 0.0,
            baseline: 0.0,
            drawing,
            display,
        }
    }
}

pub(super) fn place(layout: &IDWriteTextLayout, formulas: &mut [Formula]) -> Result<()> {
    if formulas.is_empty() {
        return Ok(());
    }
    unsafe {
        for formula in formulas.iter() {
            let drawing = &formula.drawing;
            let (ascent, descent) = if formula.display {
                (drawing.ascent, drawing.descent)
            } else {
                (drawing.ascent.max(18.0), drawing.descent.max(6.0))
            };
            attach(
                layout,
                &formula.source,
                drawing.width as f32,
                (ascent + descent) as f32,
                ascent as f32,
            )?;
        }
        let mut count = 0;
        let _ = layout.GetLineMetrics(None, &mut count);
        let mut lines = vec![DWRITE_LINE_METRICS::default(); count as usize];
        layout.GetLineMetrics(Some(&mut lines), &mut count)?;
        let mut next = formulas.iter_mut().peekable();
        let mut end = 0;
        let mut top = 0.0;
        for line in lines.into_iter().take(count as usize) {
            end += line.length as usize;
            while next
                .peek()
                .is_some_and(|formula| formula.source.start < end)
            {
                let Some(formula) = next.next() else { break };
                let mut y = 0.0;
                layout.HitTestTextPosition(
                    formula.source.start as u32,
                    false,
                    &mut formula.x,
                    &mut y,
                    &mut DWRITE_HIT_TEST_METRICS::default(),
                )?;
                formula.baseline = top + line.baseline;
            }
            top += line.height;
        }
    }
    Ok(())
}

pub(super) unsafe fn attach(
    layout: &IDWriteTextLayout,
    range: &Range<usize>,
    width: f32,
    height: f32,
    baseline: f32,
) -> Result<()> {
    let space: IDWriteInlineObject = Space(DWRITE_INLINE_OBJECT_METRICS {
        width,
        height,
        baseline,
        supportsSideways: false.into(),
    })
    .into();
    unsafe {
        layout.SetInlineObject(
            &space,
            DWRITE_TEXT_RANGE {
                startPosition: range.start as u32,
                length: range.len() as u32,
            },
        )
    }
}
