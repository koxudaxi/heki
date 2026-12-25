Our night jobs ask the carriers the same questions thousands of times, and they have begun to complain.
What they answer about a country changes once a year, and every job is a program of its own.

The functions in `areas.py`, `calendars.py` and `services.py` in `depot/integrations/carriers` should ask
each question once and keep the answer as long as the program runs. `transport_time()` stays as it is:
its answer changes during the day. Add tests for it.
