"""The rules of `verify.py` reject what they must: `python3 -m unittest discover -s benchmarks/rpc`."""
import unittest

import verify

from verify import agreed, handed_on, ignored, kind, replies, unnamed, unplanned, within

# 100 calls, 50 notifications and 20 streams, and one held stream's 30 events.
SEEN = {"unary": 100, "notifications": 50, "streams": 20, "events": 30, "aborted": 0}
DONE = {"results": 100, "refused": 0, "notified": 50, "streams": 20, "frames": 320, "finals": 20, "live_events": 31}


class Replies(unittest.TestCase):
    def test_the_checked_reply_repeated_passes(self):
        self.assertIsNone(replies({"200": 50}, 50 * 894, "200", 894))
        self.assertIsNone(replies({"202": 50}, 0, "202", 0))

    def test_an_error_answered_with_200_fails(self):
        # What `echo` posted as a stream was answered with: one event of 104 bytes where sixteen take 894.
        self.assertIn("5200 bytes", replies({"200": 50}, 50 * 104, "200", 894))

    def test_one_wrong_reply_among_many_fails(self):
        self.assertIsNotNone(replies({"200": 1000}, 999 * 894 + 104, "200", 894))

    def test_another_status_fails(self):
        self.assertIn("503", replies({"200": 49, "503": 1}, 50 * 894, "200", 894))


class Overanswered(unittest.TestCase):
    def test_the_harness_own_requests_are_offered_too(self):
        # A healthy run of 18,700 loads a second: the server also answered the cancelling clients and the probe.
        self.assertIsNone(verify.overanswered(19119, 18700 + verify.OWN_RATE))

    def test_requests_held_back_before_the_window_fail(self):
        self.assertIsNotNone(verify.overanswered(19600, 18700 + verify.OWN_RATE))


class Unplanned(unittest.TestCase):
    def test_a_load_that_waits_for_its_replies_gives_none_up(self):
        self.assertIsNone(unplanned(0, 0))
        self.assertIn("1 given up", unplanned(1, 0))

    def test_a_load_cut_off_at_its_deadline_gives_up_at_most_one_a_connection(self):
        self.assertIsNone(unplanned(256, 256))
        self.assertIsNotNone(unplanned(257, 256))


class Within(unittest.TestCase):
    def test_only_what_began_inside_the_window_is_kept_in_order_of_size(self):
        samples = [(5, 1.0), (10, 9.0), (15, 3.0), (20, 7.0)]
        self.assertEqual(within(samples, 10, 20), [3.0, 9.0])


class Unnamed(unittest.TestCase):
    def test_every_setting_the_binary_never_names_is_found(self):
        binary = b"..TURUL_RT_NATIVE_TURN..TURUL_RPC_TASK_CLASSES.."
        self.assertEqual(unnamed(["TURUL_RT_NATIVE_TURN", "TURUL_RPC_TASK_CLASSES", "OTHER"], binary), [])
        ignored = ["TURUL_RT_TOKIO_EVENT_INTERVAL", "TURUL_RPC_BLOCK_IN_PLACE"]
        self.assertEqual(unnamed(ignored, binary), ignored)


class Ignored(unittest.TestCase):
    def test_a_tokio_setting_the_runtime_does_not_report_is_found(self):
        given = {"TURUL_RT_TOKIO_EVENT_INTERVAL": "7", "TURUL_RT_TOKIO_DISABLE_LIFO_SLOT": "1", "OTHER": "1"}
        self.assertEqual(ignored(given, "workers=4;event_interval=7;lifo_slot=no"), [])
        self.assertEqual(ignored(given, "workers=4;event_interval=default;lifo_slot=no"),
                         ["TURUL_RT_TOKIO_EVENT_INTERVAL"])
        self.assertEqual(ignored({"TURUL_RT_TOKIO_NEW_ONE": "1"}, "workers=4"), ["TURUL_RT_TOKIO_NEW_ONE"])


class Kind(unittest.TestCase):
    def test_a_tokio_arm_is_named_by_what_was_changed(self):
        self.assertEqual(kind({"TURUL_BACKEND": "tokio"}), "default")
        self.assertEqual(kind({"TURUL_RT_TOKIO_EVENT_INTERVAL": "7"}), "settings")
        for change in ("TURUL_RPC_BLOCK_IN_PLACE", "TURUL_RPC_COMPUTE_WORKERS"):
            self.assertEqual(kind({change: "1", "TURUL_RT_TOKIO_EVENT_INTERVAL": "7"}), "application")


class HandedOn(unittest.TestCase):
    ASKED = {"TURUL_RPC_BLOCK_IN_PLACE": "1"}

    def test_every_call_that_does_not_yield_was_run_in_place(self):
        self.assertIsNone(handed_on(self.ASKED, 100, 100))
        self.assertIn("99 of 100", handed_on(self.ASKED, 99, 100))

    def test_the_rows_record_of_what_was_given_serves_as_the_settings(self):
        self.assertIsNone(handed_on("TURUL_RPC_BLOCK_IN_PLACE=1,TURUL_RT_TOKIO_EVENT_INTERVAL=7", 40, 40))

    def test_none_is_run_in_place_unasked(self):
        self.assertIsNone(handed_on({}, 0, 100))
        self.assertIsNotNone(handed_on({}, 1, 100))


class Agreed(unittest.TestCase):
    def test_counts_that_agree_pass(self):
        self.assertEqual(agreed(DONE, SEEN), [])

    def test_what_the_clients_gave_up_on_may_have_been_done(self):
        self.assertEqual(agreed({**DONE, "results": 103}, {**SEEN, "aborted": 3}), [])

    def test_each_disagreement_is_named(self):
        for name, changed in (
            ("refused", {"refused": 1}),
            ("results", {"results": 99}),
            ("results", {"results": 101}),
            ("notified", {"notified": 49}),
            ("finals", {"finals": 19}),
            ("frames", {"frames": 319}),
            ("frames", {"frames": 321}),
            ("frames", {"frames": 20, "finals": 20}),
            ("live_events", {"live_events": 29}),
        ):
            with self.subTest(changed=changed):
                self.assertTrue(any(name in reason for reason in agreed({**DONE, **changed}, SEEN)))


class Window(unittest.TestCase):
    def test_the_warm_up_outlasts_the_retries_of_a_dropped_connection(self):
        # A first packet dropped by a full listen queue is sent again 1 s later, and again 2 s after that.
        self.assertGreater(verify.WARM, 1 + 2)

    def test_the_window_measured_stays_three_and_a_half_seconds(self):
        self.assertEqual(verify.DURATION - verify.WARM - 0.5, 3.5)

    def test_a_row_answering_more_than_was_offered_is_refused(self):
        self.assertIsNone(verify.overanswered(50_900, 50_000))
        self.assertIsNone(verify.overanswered(51_000, 50_000))
        self.assertIn("54000/s of 50000/s", verify.overanswered(54_000, 50_000))


if __name__ == "__main__":
    unittest.main()
