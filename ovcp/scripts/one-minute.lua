-- Tells the announcer that a period is nearly over.
return {
  name = { en = "One minute left of a period", sv = "En minut kvar av en period" },
  about = {
    en = "In-game, the phones and the Stream Deck say when there is one minute left of a period, so that the announcer can announce it. By OVR's clock, which can be some seconds late, or by the clock started by hand.",
    sv = "In-game, telefonerna och Stream Deck säger till när det är en minut kvar av en period, så att speakern kan meddela det. Efter OVR:s klocka, som kan vara några sekunder sen, eller klockan som startas för hand.",
  },
  line = { en = "{before} before the end", sv = "{before} före slutet" },
  params = {
    before = { type = "seconds", min = 10, max = 600, default = 60, order = 1, label = { en = "This long before the end", sv = "Så här långt före slutet" } },
    deck = { type = "toggle", default = true, order = 20, label = { en = "On the Stream Deck's alert key too", sv = "Även på Stream Decks larmknapp" } },
    chime = { type = "toggle", default = false, order = 21, label = { en = "A soft chime in the headphones", sv = "Ett mjukt pling i hörlurarna" } },
  },
  run = function(p)
    local plan = 0 -- one higher, and what waits for its time does not come
    local told -- the period that was told of
    local gone = 0 -- when that goes away, in seconds of the day

    local function text(e)
      local en, sv
      if p.before == 60 then
        en, sv = "1 minute left", "1 minut kvar"
      elseif p.before % 60 == 0 then
        en, sv = (p.before // 60) .. " minutes left", (p.before // 60) .. " minuter kvar"
      else
        en, sv = p.before .. " seconds left", p.before .. " sekunder kvar"
      end
      if e.overtime then
        return { en = en .. " of the overtime: announce it", sv = sv .. " av förlängningen: säg till" }
      end
      local nth = ({ "1st", "2nd", "3rd" })[e.period] or (e.period .. "th")
      -- what the sport calls it
      local called = ({ handball = { "half", "halvlek" }, basketball = { "quarter", "period" } })[ovdj.state().sport or ""] or { "period", "period" }
      return { en = en .. " of the " .. nth .. " " .. called[1] .. ": announce it", sv = sv .. " av " .. called[2] .. " " .. e.period .. ": säg till" }
    end

    -- `left` counts down; without it the clock stands still.
    local function tell(e, left)
      told, gone = e.period, ovdj.state().wall + (left or 20)
      ovdj.alert({ id = "minute", text = text(e), ends = left, deck = p.deck, chime = p.chime })
    end

    ovdj.on("clock", function(e)
      plan = plan + 1
      if not e.left or e.left <= 0 then
        return ovdj.alert({ id = "minute" })
      end
      local runs = e.running ~= false
      if e.left > p.before then
        told = nil
        ovdj.alert({ id = "minute" }) -- the clock was set back
        -- OVR's clock comes in steps: the moment is between two of them
        if runs and e.left - p.before <= 15 then
          local is = plan
          ovdj.after((e.left - p.before) * 1000, function()
            if plan == is then
              tell(e, p.before)
            end
          end)
        end
      elseif told ~= e.period or ovdj.state().wall < gone then
        tell(e, runs and e.left or nil) -- new, or the same one by the clock as it is now
      end
    end)
  end,
}
