# Use a Debug target ELF and connect to its paused native guest first.
# Observe the complete deduplicated physical lock slice at the original
# request and successful-held boundaries, without changing synchronization.
# If this exact image omits argument DWARF, first check its entry disassembly,
# then supply the actual count locations with $turn_count_expression and
# $turn_held_count_expression. Do not reuse another image's register layout.
# Raw symbol or address breakpoints may be supplied with $turn_request_boundary
# and $turn_held_boundary when the debugger cannot decode the target symbols.
set pagination off
set confirm off
set print frame-arguments none
python
import gdb
import json

def configured(name):
    expression = gdb.convenience_variable(name)
    return expression.string() if expression is not None else None

class Boundary(gdb.Breakpoint):
    def __init__(self, name, function, expression):
        super().__init__(function, internal=True)
        self.boundary = name
        self.count_expression = expression
        self.calls = 0
        self.maximum = 0
        self.unavailable = 0
        self.threads = {}

    def stop(self):
        self.calls += 1
        try:
            if self.count_expression:
                count = int(gdb.parse_and_eval(self.count_expression))
            elif self.boundary == "requested":
                count = int(gdb.selected_frame().read_var("count"))
            else:
                participant = gdb.selected_frame().read_var("self")
                count = int(participant.dereference()["count"])
        except (gdb.error, ValueError, TypeError) as error:
            self.unavailable += 1
            if self.unavailable == 1:
                print("turn-" + self.boundary + "-unavailable," + str(error))
                gdb.execute("info args")
            return False
        thread = gdb.selected_thread().num
        self.threads[thread] = max(self.threads.get(thread, 0), count)
        if count > self.maximum:
            self.maximum = count
            print("turn-" + self.boundary + "-peak," + json.dumps({"count": count, "call": self.calls,
                "thread": thread, "sp": int(gdb.parse_and_eval("$sp"))}))
            gdb.execute("bt 8")
        return False

    def summary(self):
        return {"calls": self.calls, "maximum": self.maximum,
                "unavailable": self.unavailable, "threads": self.threads,
                "argument": self.count_expression or ("DWARF count" if
                    self.boundary == "requested" else "DWARF self.count")}

requested = Boundary("requested", configured("turn_request_boundary") or
                     "limen_server::utils::sync::local::begin_turn",
                     configured("turn_count_expression"))
held = Boundary("held", configured("turn_held_boundary") or
                "limen_server::utils::sync::local::TurnParticipation::held",
                configured("turn_held_count_expression"))
try:
    gdb.execute("continue")
except gdb.error as error:
    print("turn-observer-stop," + str(error))
print("turn-summary," + json.dumps({"requested": requested.summary(),
                                   "held": held.summary()}))
end
