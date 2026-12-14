@group(0) @binding(0) var<storage, read> buf0: array<u32>;
@group(0) @binding(1) var<storage, read_write> buf1: array<u32>;
@group(0) @binding(2) var<storage, read_write> buf2: array<u32>;
var<private> invocation_x: u32;
var<private> fault: u32;
struct Status {
  code: atomic<u32>,
}
@group(1) @binding(0) var<storage, read_write> status: Status;
struct View_8_ {
  f0: Point_8_,
  f1: Fixed_8_,
  f2: u32,
  f3: u32,
}
struct Point_8_ {
  f0: Fixed_8_,
  f1: Fixed_8_,
}
struct Fixed_8_ {
  f0: bool,
  f1: array<u32, 8>,
}
struct Rgb {
  f0: u32,
  f1: u32,
  f2: u32,
}
fn main_() {
  var v0: View_8_;
  var v4: u32;
  var v9: u32;
  var v11: u32;
  var v14: Point_8_;
  var v17: u32;
  var v19: u32;
  var v20: u32;
  var v25: u32;
  var r4: View_8_;
  v0 = view_of_frame();
  if fault != 0u {
    return;
  }
  r4 = v0;
  v4 = global_x();
  if v4 < (r4.f2 * r4.f3) {
    v9 = r4.f2;
    if v9 == 0u {
      fault = 18u;
      return;
    }
    v11 = r4.f2;
    if v11 == 0u {
      fault = 18u;
      return;
    }
    v14 = plane_point(r4, v4 % v9, v4 / v11);
    if fault != 0u {
      return;
    }
    v17 = load(2u);
    if fault != 0u {
      return;
    }
    v19 = escape_count(v14, v17);
    if fault != 0u {
      return;
    }
    v20 = v19;
    store(v4, v20);
    if fault != 0u {
      return;
    }
    v25 = palette(v20);
    if fault != 0u {
      return;
    }
    store_(v4, v25);
    if fault != 0u {
      return;
    }
  }
  return;
}
fn view_of_frame() -> View_8_ {
  var v1: Fixed_8_;
  var v3: Fixed_8_;
  var v6: Fixed_8_;
  var v9: u32;
  var v12: u32;
  v1 = fixed_at(3u);
  if fault != 0u {
    return View_8_();
  }
  v3 = fixed_at(12u);
  if fault != 0u {
    return View_8_();
  }
  v6 = fixed_at(21u);
  if fault != 0u {
    return View_8_();
  }
  v9 = load(0u);
  if fault != 0u {
    return View_8_();
  }
  v12 = load(1u);
  if fault != 0u {
    return View_8_();
  }
  return View_8_(Point_8_(v1, v3), v6, v9, v12);
}
fn fixed_at(base: u32) -> Fixed_8_ {
  var v12: u32;
  var v16: u32;
  var v17: u32;
  var v20: u32;
  var v26: u32;
  var r1: array<u32, 8>;
  var r2: u32;
  var t1: u32;
  var t2: u32;
  var t3: u32;
  r1 = array<u32, 8>(0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u);
  r2 = 0u;
  loop {
    if r2 < 8u {
      t1 = base + 1u;
      if t1 < base {
        fault = 17u;
        return Fixed_8_();
      }
      v12 = t1;
      t2 = v12 + r2;
      if t2 < v12 {
        fault = 17u;
        return Fixed_8_();
      }
      v16 = load(t2);
      if fault != 0u {
        return Fixed_8_();
      }
      v17 = r2;
      if v17 >= 8u {
        fault = 50u;
        return Fixed_8_();
      }
      r1[v17] = v16;
      v20 = r2;
      t3 = v20 + 1u;
      if t3 < v20 {
        fault = 17u;
        return Fixed_8_();
      }
      r2 = t3;
    } else {
      break;
    }
  }
  v26 = load(base);
  if fault != 0u {
    return Fixed_8_();
  }
  return Fixed_8_(v26 != 0u, r1);
}
fn load(index: u32) -> u32 {
  if index >= arrayLength(&buf0) {
    fault = 50u;
    return 0u;
  }
  return buf0[index];
}
fn global_x() -> u32 {
  return invocation_x;
}
fn plane_point(self_: View_8_, x: u32, y: u32) -> Point_8_ {
  var v10: Fixed_8_;
  var v18: Fixed_8_;
  var v21: Fixed_8_;
  var v22: Fixed_8_;
  var v25: Fixed_8_;
  var v26: Fixed_8_;
  v10 = half_pixels_from_middle((2u * x) + 1u, self_.f2);
  v18 = half_pixels_from_middle((2u * y) + 1u, self_.f3);
  v21 = mul(v10, self_.f1);
  if fault != 0u {
    return Point_8_();
  }
  v22 = add(self_.f0.f0, v21);
  if fault != 0u {
    return Point_8_();
  }
  v25 = mul(v18, self_.f1);
  if fault != 0u {
    return Point_8_();
  }
  v26 = sub(self_.f0.f1, v25);
  if fault != 0u {
    return Point_8_();
  }
  return Point_8_(v22, v26);
}
fn half_pixels_from_middle(doubled: u32, extent: u32) -> Fixed_8_ {
  var p2: Fixed_8_;
  if doubled >= extent {
    p2 = integer(false, doubled - extent);
  } else {
    p2 = integer(true, extent - doubled);
  }
  return p2;
}
fn integer(negative: bool, magnitude: u32) -> Fixed_8_ {
  var r0: Fixed_8_;
  r0 = zero();
  r0.f1[7u] = magnitude;
  r0.f0 = negative;
  return r0;
}
fn zero() -> Fixed_8_ {
  return Fixed_8_(false, array<u32, 8>(0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u));
}
fn mul(self_: Fixed_8_, other: Fixed_8_) -> Fixed_8_ {
  var r2: Fixed_8_;
  r2 = Fixed_8_(self_.f0 != other.f0, array<u32, 8>(0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u));
  multiply_magnitudes(&r2, self_, other);
  if fault != 0u {
    return Fixed_8_();
  }
  return r2;
}
fn multiply_magnitudes(result: ptr<function, Fixed_8_>, left: Fixed_8_, right: Fixed_8_) {
  var v19: u32;
  var v21: u32;
  var v23: u32;
  var v29: u32;
  var v32: u32;
  var v65: u32;
  var v67: u32;
  var v93: u32;
  var v97: u32;
  var v100: u32;
  var r0: u32;
  var r1: u32;
  var r2: u32;
  var r3: u32;
  var r4: u32;
  var r5: u32;
  var r6: u32;
  r0 = 0u;
  r1 = 0u;
  loop {
    if r1 < 8u {
      r2 = 0u;
      r3 = 0u;
      loop {
        if r3 < 8u {
          v19 = r3;
          if v19 >= 8u {
            fault = 50u;
            return;
          }
          v21 = r3;
          if v21 >= 8u {
            fault = 50u;
            return;
          }
          v23 = r1;
          if v23 >= 8u {
            fault = 50u;
            return;
          }
          v29 = ((*result).f1[v19] + (left.f1[v21] * right.f1[v23])) + r2;
          v32 = r3;
          if v32 >= 8u {
            fault = 50u;
            return;
          }
          (*result).f1[v32] = v29 & 8191u;
          r2 = v29 >> 13u;
          r3 = r3 + 1u;
        } else {
          break;
        }
      }
      if r1 < 7u {
        r0 = (*result).f1[0u];
        r4 = 0u;
        loop {
          if r4 < 7u {
            v65 = r4 + 1u;
            if v65 >= 8u {
              fault = 50u;
              return;
            }
            v67 = r4;
            if v67 >= 8u {
              fault = 50u;
              return;
            }
            (*result).f1[v67] = (*result).f1[v65];
            r4 = r4 + 1u;
          } else {
            break;
          }
        }
        (*result).f1[7u] = r2;
      } else {
        r5 = r0 >> 12u;
        r6 = 0u;
        loop {
          if r6 < 8u {
            v93 = r6;
            if v93 >= 8u {
              fault = 50u;
              return;
            }
            v97 = (*result).f1[v93] + r5;
            v100 = r6;
            if v100 >= 8u {
              fault = 50u;
              return;
            }
            (*result).f1[v100] = v97 & 8191u;
            r5 = v97 >> 13u;
            r6 = r6 + 1u;
          } else {
            break;
          }
        }
      }
      r1 = r1 + 1u;
    } else {
      break;
    }
  }
  return;
}
fn add(self_: Fixed_8_, other: Fixed_8_) -> Fixed_8_ {
  var v16: bool;
  var r2: Fixed_8_;
  r2 = Fixed_8_(self_.f0, array<u32, 8>(0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u));
  if self_.f0 == other.f0 {
    add_magnitudes(&r2, self_, other);
    if fault != 0u {
      return Fixed_8_();
    }
  } else {
    v16 = magnitude_less(self_, other);
    if fault != 0u {
      return Fixed_8_();
    }
    if v16 {
      r2.f0 = other.f0;
      subtract_magnitudes(&r2, other, self_);
      if fault != 0u {
        return Fixed_8_();
      }
    } else {
      subtract_magnitudes(&r2, self_, other);
      if fault != 0u {
        return Fixed_8_();
      }
    }
  }
  return r2;
}
fn add_magnitudes(result: ptr<function, Fixed_8_>, a: Fixed_8_, b: Fixed_8_) {
  var v11: u32;
  var v13: u32;
  var v18: u32;
  var v21: u32;
  var r0: u32;
  var r1: u32;
  r0 = 0u;
  r1 = 0u;
  loop {
    if r1 < 8u {
      v11 = r1;
      if v11 >= 8u {
        fault = 50u;
        return;
      }
      v13 = r1;
      if v13 >= 8u {
        fault = 50u;
        return;
      }
      v18 = (a.f1[v11] + b.f1[v13]) + r0;
      v21 = r1;
      if v21 >= 8u {
        fault = 50u;
        return;
      }
      (*result).f1[v21] = v18 & 8191u;
      r0 = v18 >> 13u;
      r1 = r1 + 1u;
    } else {
      break;
    }
  }
  return;
}
fn magnitude_less(a: Fixed_8_, b: Fixed_8_) -> bool {
  var v14: u32;
  var v16: u32;
  var v19: u32;
  var v21: u32;
  var r0: u32;
  r0 = 8u;
  loop {
    if r0 > 0u {
      r0 = r0 - 1u;
      v14 = r0;
      if v14 >= 8u {
        fault = 50u;
        return false;
      }
      v16 = r0;
      if v16 >= 8u {
        fault = 50u;
        return false;
      }
      if a.f1[v14] != b.f1[v16] {
        v19 = r0;
        if v19 >= 8u {
          fault = 50u;
          return false;
        }
        v21 = r0;
        if v21 >= 8u {
          fault = 50u;
          return false;
        }
        return a.f1[v19] < b.f1[v21];
      }
    } else {
      break;
    }
  }
  return false;
}
fn subtract_magnitudes(result: ptr<function, Fixed_8_>, larger: Fixed_8_, smaller: Fixed_8_) {
  var v12: u32;
  var v15: u32;
  var v20: u32;
  var v23: u32;
  var r0: u32;
  var r1: u32;
  r0 = 0u;
  r1 = 0u;
  loop {
    if r1 < 8u {
      v12 = r1;
      if v12 >= 8u {
        fault = 50u;
        return;
      }
      v15 = r1;
      if v15 >= 8u {
        fault = 50u;
        return;
      }
      v20 = ((8192u + larger.f1[v12]) - smaller.f1[v15]) - r0;
      v23 = r1;
      if v23 >= 8u {
        fault = 50u;
        return;
      }
      (*result).f1[v23] = v20 & 8191u;
      r0 = 1u - (v20 >> 13u);
      r1 = r1 + 1u;
    } else {
      break;
    }
  }
  return;
}
fn sub(self_: Fixed_8_, other: Fixed_8_) -> Fixed_8_ {
  var v3: Fixed_8_;
  v3 = add(self_, neg(other));
  if fault != 0u {
    return Fixed_8_();
  }
  return v3;
}
fn neg(self_: Fixed_8_) -> Fixed_8_ {
  return Fixed_8_(!self_.f0, self_.f1);
}
fn escape_count(c: Point_8_, limit: u32) -> u32 {
  var v13: Point_8_;
  var v25: bool;
  var r0: Point_8_;
  var r1: u32;
  r0 = origin();
  r1 = 0u;
  loop {
    if r1 < limit {
      v13 = step(r0, c);
      if fault != 0u {
        return 0u;
      }
      r0 = v13;
      r1 = r1 + 1u;
      v25 = escaped(r0);
      if fault != 0u {
        return 0u;
      }
      if v25 {
        return r1;
      }
    } else {
      break;
    }
  }
  return 0u;
}
fn origin() -> Point_8_ {
  return Point_8_(zero(), zero());
}
fn step(self_: Point_8_, c: Point_8_) -> Point_8_ {
  var v4: Fixed_8_;
  var v5: Fixed_8_;
  var v8: Fixed_8_;
  var v9: Fixed_8_;
  var v12: Fixed_8_;
  var v13: Fixed_8_;
  var v14: Fixed_8_;
  var v16: Fixed_8_;
  var v17: Fixed_8_;
  var v19: Fixed_8_;
  v4 = mul(self_.f0, self_.f0);
  if fault != 0u {
    return Point_8_();
  }
  v5 = v4;
  v8 = mul(self_.f1, self_.f1);
  if fault != 0u {
    return Point_8_();
  }
  v9 = v8;
  v12 = mul(self_.f0, self_.f1);
  if fault != 0u {
    return Point_8_();
  }
  v13 = v12;
  v14 = sub(v5, v9);
  if fault != 0u {
    return Point_8_();
  }
  v16 = add(v14, c.f0);
  if fault != 0u {
    return Point_8_();
  }
  v17 = add(v13, v13);
  if fault != 0u {
    return Point_8_();
  }
  v19 = add(v17, c.f1);
  if fault != 0u {
    return Point_8_();
  }
  return Point_8_(v16, v19);
}
fn escaped(self_: Point_8_) -> bool {
  var v3: Fixed_8_;
  var v4: Fixed_8_;
  var v7: Fixed_8_;
  var v8: Fixed_8_;
  var v9: Fixed_8_;
  var v11: bool;
  v3 = mul(self_.f0, self_.f0);
  if fault != 0u {
    return false;
  }
  v4 = v3;
  v7 = mul(self_.f1, self_.f1);
  if fault != 0u {
    return false;
  }
  v8 = v7;
  v9 = add(v4, v8);
  if fault != 0u {
    return false;
  }
  v11 = exceeds_four(v9);
  if fault != 0u {
    return false;
  }
  return v11;
}
fn exceeds_four(self_: Fixed_8_) -> bool {
  var v3: u32;
  var v5: u32;
  var v20: u32;
  var r0: u32;
  v3 = 8u - 1u;
  if v3 >= 8u {
    fault = 50u;
    return false;
  }
  v5 = self_.f1[v3];
  if v5 != 4u {
    return v5 > 4u;
  } else {
    r0 = 0u;
    loop {
      if r0 < 7u {
        v20 = r0;
        if v20 >= 8u {
          fault = 50u;
          return false;
        }
        if self_.f1[v20] != 0u {
          return true;
        } else {
          r0 = r0 + 1u;
        }
      } else {
        break;
      }
    }
    return false;
  }
}
fn store(index: u32, value: u32) {
  if index >= arrayLength(&buf1) {
    fault = 50u;
    return;
  }
  buf1[index] = value;
  return;
}
fn palette(count: u32) -> u32 {
  var v15: u32;
  var v18: u32;
  var v23: u32;
  var v30: u32;
  var v31: u32;
  var v33: Rgb;
  var v35: Rgb;
  var v38: u32;
  var v41: u32;
  var v44: u32;
  if count == 0u {
    return pack(9u, 8u, 16u);
  } else {
    if 40u == 0u {
      fault = 18u;
      return 0u;
    }
    v15 = count % 40u;
    if 8u == 0u {
      fault = 18u;
      return 0u;
    }
    v18 = v15 / 8u;
    if 5u == 0u {
      fault = 18u;
      return 0u;
    }
    v23 = (v18 + 1u) % 5u;
    if 8u == 0u {
      fault = 18u;
      return 0u;
    }
    if 8u == 0u {
      fault = 18u;
      return 0u;
    }
    v30 = ease(((v15 % 8u) * 255u) / 8u);
    if fault != 0u {
      return 0u;
    }
    v31 = v30;
    v33 = anchor(v18);
    v35 = anchor(v23);
    v38 = blend(v33.f0, v35.f0, v31);
    if fault != 0u {
      return 0u;
    }
    v41 = blend(v33.f1, v35.f1, v31);
    if fault != 0u {
      return 0u;
    }
    v44 = blend(v33.f2, v35.f2, v31);
    if fault != 0u {
      return 0u;
    }
    return pack(v38, v41, v44);
  }
}
fn pack(r: u32, g: u32, b: u32) -> u32 {
  return ((r | (g << 8u)) | (b << 16u)) | 4278190080u;
}
fn ease(t: u32) -> u32 {
  if 65025u == 0u {
    fault = 18u;
    return 0u;
  }
  return ((t * t) * (765u - (2u * t))) / 65025u;
}
fn anchor(i: u32) -> Rgb {
  var p1: Rgb;
  var p2: Rgb;
  var p3: Rgb;
  var p4: Rgb;
  if i == 0u {
    p1 = Rgb(91u, 100u, 246u);
  } else {
    if i == 1u {
      p2 = Rgb(224u, 63u, 199u);
    } else {
      if i == 2u {
        p3 = Rgb(250u, 160u, 56u);
      } else {
        if i == 3u {
          p4 = Rgb(46u, 195u, 145u);
        } else {
          p4 = Rgb(38u, 154u, 209u);
        }
        p3 = p4;
      }
      p2 = p3;
    }
    p1 = p2;
  }
  return p1;
}
fn blend(from_: u32, to: u32, e: u32) -> u32 {
  var p3: u32;
  if to >= from_ {
    if 255u == 0u {
      fault = 18u;
      return 0u;
    }
    p3 = from_ + (((to - from_) * e) / 255u);
  } else {
    if 255u == 0u {
      fault = 18u;
      return 0u;
    }
    p3 = from_ - (((from_ - to) * e) / 255u);
  }
  return p3;
}
fn store_(index: u32, value: u32) {
  if index >= arrayLength(&buf2) {
    fault = 50u;
    return;
  }
  buf2[index] = value;
  return;
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  invocation_x = id.x;
  main_();
  if fault != 0u {
    atomicStore(&status.code, fault);
  }
}
