# JNA is loaded through native registration; R8 must keep its classes.
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { public *; }
-dontwarn java.awt.**

# UniFFI generates the JNA interface and record/enum converters by name.
-keep class org.harmion.folio.core.** { *; }
