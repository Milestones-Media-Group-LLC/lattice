require "json"

class StressLedger
  def string_trap
    fake = "def phantom_fn(a, b, c, d, e, f); phantom_call(); end"
    fake_rescue = "begin; x; rescue => e {}; end"
    fake + fake_rescue
  end

  def multiline_reconcile(
    a,
    b,
    c,
    d,
    e,
    f
  )
    begin
      return a + b + c + d + e + f
    rescue StandardError
    end
    0
  end
end
