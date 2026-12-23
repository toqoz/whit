----------------------------- MODULE Resume -----------------------------
EXTENDS Integers

(*
One account, successful pushes, pulls that commit, fail transiently or
defer. No outages, authorization block, delivery alarms or push failures.
Time advances by one second. Parity makes time visible after a deadline.
Only the last four variables observe the history. They never choose a job.
*)
VARIABLES job, push, sync, refresh, alarm, failed, parity,
          demand, held, owePush, hadFailure
vars == <<job, push, sync, refresh, alarm, failed, parity,
          demand, held, owePush, hadFailure>>

None == -1
WantSync == refresh \/ sync \/ alarm = 0

Init ==
    /\ job = "Idle" /\ push = FALSE /\ sync = FALSE /\ refresh = FALSE
    /\ alarm = None /\ failed = FALSE /\ parity = FALSE
    /\ demand = FALSE /\ held = FALSE /\ owePush = FALSE /\ hadFailure = FALSE

Tick ==
    /\ parity' = ~parity
    /\ alarm' = IF alarm > 0 THEN alarm - 1 ELSE alarm
    /\ UNCHANGED <<job, push, sync, refresh, failed, demand, held, owePush, hadFailure>>

Refresh ==
    /\ refresh' = TRUE /\ demand' = TRUE /\ held' = FALSE
    /\ UNCHANGED <<job, push, sync, alarm, failed, parity, owePush, hadFailure>>

Resumed ==
    /\ push' = TRUE /\ owePush' = TRUE
    /\ sync' = (sync \/ alarm # None)
    /\ alarm' = None /\ failed' = FALSE /\ hadFailure' = FALSE
    /\ UNCHANGED <<job, refresh, parity, demand, held>>

StartSync ==
    /\ job = "Idle" /\ WantSync
    /\ job' = "Sync" /\ push' = FALSE /\ sync' = FALSE /\ refresh' = FALSE
    \* An early refresh also takes the outstanding retry, keeping its count.
    /\ alarm' = None
    /\ demand' = FALSE /\ owePush' = FALSE
    /\ UNCHANGED <<failed, parity, held, hadFailure>>

StartPush ==
    /\ job = "Idle" /\ push /\ ~WantSync
    /\ job' = "Push" /\ push' = FALSE /\ owePush' = FALSE
    /\ UNCHANGED <<sync, refresh, alarm, failed, parity, demand, held, hadFailure>>

Transient ==
    /\ job = "Sync" /\ job' = "Idle"
    /\ alarm' = IF failed THEN 4 ELSE 2
    /\ failed' = TRUE /\ hadFailure' = TRUE
    /\ UNCHANGED <<push, sync, refresh, parity, demand, held, owePush>>

Defer ==
    /\ job = "Sync" /\ job' = "Idle"
    /\ alarm' = None /\ failed' = FALSE /\ hadFailure' = FALSE
    \* An explicit request during this job already calls for the next one.
    /\ held' = ~demand
    /\ UNCHANGED <<push, sync, refresh, parity, demand, owePush>>

Success ==
    /\ job = "Sync" /\ job' = "Idle"
    /\ alarm' = None /\ failed' = FALSE /\ hadFailure' = FALSE
    /\ UNCHANGED <<push, sync, refresh, parity, demand, held, owePush>>

Pushed ==
    /\ job = "Push" /\ job' = "Idle"
    /\ UNCHANGED <<push, sync, refresh, alarm, failed, parity, demand, held, owePush, hadFailure>>

Poll == StartSync \/ StartPush
Complete == Transient \/ Defer \/ Success \/ Pushed
Next == Complete \/ Poll \/ Refresh \/ Resumed \/ Tick

Spec ==
    /\ Init /\ [][Next]_vars
    /\ WF_vars(Tick) /\ WF_vars(Poll) /\ WF_vars(Complete)

NoExtraSync == held => job # "Sync"
KeepExplicitRefresh == demand => refresh
RetryDelay == [][Transient => alarm' = (IF hadFailure THEN 4 ELSE 2)]_vars

RefreshStarts == demand ~> ~demand
RecoveryPushStarts == push ~> ~push
RetryStarts == (job # "Sync" /\ (sync \/ alarm # None)) ~> (job = "Sync")
ResumeServed == owePush ~> ~owePush
==========================================================================
