package io.github.laughingparrot.fortinetautologin

import android.content.Context
import android.net.ConnectivityManager
import android.net.ConnectivityManager.NetworkCallback
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest

/** Tells the Rust code about the Wi-Fi, its login page and a VPN. */
class Networks(context: Context) {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private var wifi: Network? = null
    private var captive = false
    private var place: String? = null
    private var vpn: String? = null

    fun watch() {
        val local = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
            .build()
        manager.registerNetworkCallback(local, object : NetworkCallback() {
            override fun onAvailable(network: Network) = change { wifi = network; captive = false; place = null }
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = change {
                if (network == wifi) captive = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
            }
            override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) = change {
                if (network == wifi) place = describe(link)
            }
            override fun onLost(network: Network) = change { if (network == wifi) { wifi = null; captive = false; place = null } }
        })
        // This app's own default network is a VPN only if the VPN includes the app.
        manager.registerDefaultNetworkCallback(object : NetworkCallback() {
            private var tunnel = false
            private var name = "VPN"
            override fun onAvailable(network: Network) { tunnel = false }
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                tunnel = caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                change { vpn = if (tunnel) name else null }
            }
            override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) {
                name = link.interfaceName ?: "tun"
                if (tunnel) change { vpn = name }
            }
            override fun onLost(network: Network) = change { tunnel = false; vpn = null }
        })
        Native.onStatus = { status ->
            // Makes Android look again, so it stops showing its own login page.
            val now = synchronized(this) { wifi.takeIf { captive } }
            if (status == "online" && now != null) manager.reportNetworkConnectivity(now, true)
        }
    }

    /** The router and DNS servers. Android hides the router's hardware address. */
    private fun describe(link: LinkProperties): String {
        val routers = link.routes.filter { it.isDefaultRoute }.mapNotNull { it.gateway?.hostAddress }
        return (routers + link.dnsServers.map { it.hostAddress }).joinToString(" ")
    }

    @Synchronized
    private fun change(update: () -> Unit) {
        update()
        Native.network(wifi?.networkHandle ?: 0, captive, place, vpn)
    }
}
