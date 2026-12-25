The event system of the group asks us to send less. A night job that finishes 2,000 records makes 2,000
requests, one for each call of `publish()` in `depot/core/events.py`.

`Outbox` in `depot/integrations/events/outbox.py` takes any number of messages and sends them in one request.
Use it everywhere instead of `publish()`, so that a function that publishes in a loop makes one request, and
delete `publish()`. Everybody who listens must get the same messages as today. Change the tests where they need it.
