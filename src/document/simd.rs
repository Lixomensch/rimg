use std::arch::x86_64::*;

#[target_feature(enable = "avx2")]
pub(super) fn bilinear([a, b, c, d]: [[u8; 4]; 4], fx: f64, fy: f64) -> [u8; 4] {
    let load = |pixel: [u8; 4]| {
        _mm256_cvtepi32_pd(_mm_cvtepu8_epi32(_mm_cvtsi32_si128(i32::from_le_bytes(
            pixel,
        ))))
    };

    let [left, right, top, bottom] = [1.0 - fx, fx, 1.0 - fy, fy].map(|w| _mm256_set1_pd(w));
    let upper = _mm256_add_pd(_mm256_mul_pd(load(a), left), _mm256_mul_pd(load(b), right));
    let lower = _mm256_add_pd(_mm256_mul_pd(load(c), left), _mm256_mul_pd(load(d), right));
    let values = _mm256_add_pd(_mm256_mul_pd(upper, top), _mm256_mul_pd(lower, bottom));

    // The channels are non-negative. Match scalar round(), including ties and
    // values just below a tie that would round up after adding 0.5.
    let floor = _mm256_floor_pd(values);
    let increment = _mm256_cmp_pd::<_CMP_GE_OQ>(_mm256_sub_pd(values, floor), _mm256_set1_pd(0.5));
    let rounded = _mm256_add_pd(floor, _mm256_and_pd(increment, _mm256_set1_pd(1.0)));

    let integers = _mm256_cvttpd_epi32(rounded);
    let shorts = _mm_packus_epi32(integers, integers);
    _mm_cvtsi128_si32(_mm_packus_epi16(shorts, shorts)).to_le_bytes()
}
